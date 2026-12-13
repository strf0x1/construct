//! Approvals for frozen developer operations. Session grants compare the full
//! request, including executable, working directory and input, rather than a
//! command name or an operation kind. They never widen the shell sandbox.

use super::perms::{UNSANDBOXED, raced, tier2::Tier2};
use super::rules::RuleOutcome;
use super::{OperationAsk, Perms, Request, Verdict};
use crate::event::Event;
use tokio::sync::watch;

impl Perms {
    /// Authorize this exact execution plan. Reusable grants are session-only;
    /// a different destination, input or executable requires another answer.
    pub async fn operation(&self, req: OperationAsk, cancel: watch::Receiver<bool>) -> bool {
        let (mut source, mut reason) = (None, None);
        if let Some((outcome, rule)) = self.rules.check_operation(&req.operation, &req.scope) {
            match outcome {
                RuleOutcome::Deny => {
                    self.record(Event::Operation {
                        operation: req.operation,
                        scope: req.scope,
                        detail: req.detail,
                        decision: "auto_deny".into(),
                        source: Some(outcome.source().into()),
                        reason: Some(rule),
                    });
                    return false;
                }
                RuleOutcome::Allow => {
                    self.record(Event::Operation {
                        operation: req.operation,
                        scope: req.scope,
                        detail: req.detail,
                        decision: "auto_allow".into(),
                        source: Some(outcome.source().into()),
                        reason: Some(rule),
                    });
                    return true;
                }
                RuleOutcome::Ask => {
                    source = Some(outcome.source().into());
                    reason = Some(rule);
                }
            }
        }
        let granted = self.operations.lock().unwrap_or_else(|e| e.into_inner()).contains(&req);
        // Never let Tier 2 auto-approve persistent wake writes, executable
        // script approvals (ADR 0079) or running without a sandbox (ADR 0086).
        let jev_eligible = !granted
            && source.is_none()
            && !matches!(req.operation.as_str(), "wake.persist" | "script.approve" | UNSANDBOXED);
        let shadow_ctx = (!granted).then(|| {
            self.action_context(
                "operation",
                &format!("{} ({}): {}", req.operation, req.scope, req.detail),
                vec![],
                None,
                &format!("operation: {}", req.operation),
            )
        });
        let mut escalated = false;
        if let Some(ctx) = shadow_ctx.as_ref() {
            match self.classify_bucket3(ctx, jev_eligible).await {
                Tier2::Skip => {}
                Tier2::AutoAllow { source: s, reason: r } => {
                    self.record(Event::Operation {
                        operation: req.operation,
                        scope: req.scope,
                        detail: req.detail,
                        decision: "auto_allow".into(),
                        source: Some(s),
                        reason: Some(r),
                    });
                    return true;
                }
                Tier2::FailClosed { source: s, reason: r, escalated: esc } => {
                    source = Some(s);
                    reason = Some(r);
                    escalated = esc;
                }
            }
        }
        let verdict = if *cancel.borrow() {
            Verdict::Cancel
        } else if granted {
            Verdict::Session
        } else {
            let ask = self.asker();
            if ask.interactive() {
                raced(ask.ask(Request::Operation(req.clone())), cancel).await.verdict
            } else {
                Verdict::Deny
            }
        };
        let verdict = if verdict == Verdict::Always { Verdict::Deny } else { verdict };
        if verdict == Verdict::Session && !granted {
            self.operations.lock().unwrap_or_else(|e| e.into_inner()).push(req.clone());
        }
        let decision = if !self.asker().interactive() && escalated { "escalated" } else { verdict.word() };
        self.record(Event::Operation {
            operation: req.operation,
            scope: req.scope,
            detail: req.detail,
            decision: decision.into(),
            source,
            reason,
        });
        if let Some(ctx) = shadow_ctx {
            let v_str = if self.asker().interactive() { verdict.word() } else { "headless_deny" };
            self.spawn_shadow(ctx, v_str);
        }
        verdict.allows()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::home::Paths;
    use crate::permission::{Ask, Decision};
    use crate::sandbox::Policy;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    struct Answers {
        values: Mutex<VecDeque<Verdict>>,
        requests: Mutex<Vec<Request>>,
    }

    #[async_trait::async_trait]
    impl Ask for Answers {
        async fn ask(&self, request: Request) -> Decision {
            self.requests.lock().unwrap().push(request);
            Decision { verdict: self.values.lock().unwrap().pop_front().unwrap_or(Verdict::Deny), folder: false }
        }
    }

    fn setup(values: &[Verdict]) -> (Perms, Arc<Answers>) {
        let perms = Perms::new(&Paths { home: std::env::temp_dir() }, Policy::default());
        let answers =
            Arc::new(Answers { values: Mutex::new(values.iter().copied().collect()), requests: Mutex::new(vec![]) });
        perms.set_ask(answers.clone());
        (perms, answers)
    }

    fn request() -> OperationAsk {
        OperationAsk {
            operation: "issue_create".into(),
            scope: "github.com/owner/repo".into(),
            detail: "executable=/usr/bin/gh cwd=/private/tmp/construct input={title: bug, body: reproduction}".into(),
            headline: None,
        }
    }

    fn cancel() -> watch::Receiver<bool> {
        watch::channel(false).1
    }

    #[tokio::test]
    async fn session_grant_only_reuses_the_complete_execution_plan() {
        let (perms, answers) = setup(&[Verdict::Session]);
        let req = request();
        assert!(perms.operation(req.clone(), cancel()).await);
        assert!(perms.operation(req.clone(), cancel()).await);
        let mut changed = req.clone();
        changed.detail.push_str(" substituted body");
        assert!(!perms.operation(changed, cancel()).await);
        let mut changed = req.clone();
        changed.scope = "github.com/owner/other".into();
        assert!(!perms.operation(changed, cancel()).await);
        let mut changed = req;
        changed.operation = "push".into();
        assert!(!perms.operation(changed, cancel()).await);
        assert_eq!(answers.requests.lock().unwrap().len(), 4);
    }

    #[tokio::test]
    async fn once_denial_and_unsupported_always_do_not_grant_future_calls() {
        let (perms, answers) = setup(&[Verdict::Once, Verdict::Deny, Verdict::Always]);
        assert!(perms.operation(request(), cancel()).await);
        assert!(!perms.operation(request(), cancel()).await);
        assert!(!perms.operation(request(), cancel()).await);
        assert!(!perms.operation(request(), cancel()).await);
        assert_eq!(answers.requests.lock().unwrap().len(), 4);
    }

    #[tokio::test]
    async fn cancellation_cannot_use_the_host_grant() {
        let (perms, answers) = setup(&[Verdict::Session]);
        assert!(perms.operation(request(), cancel()).await);
        let cancelled = watch::channel(true).1;
        assert!(!perms.operation(request(), cancelled).await);
        assert_eq!(answers.requests.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn headless_denies() {
        let perms = Perms::new(&Paths { home: std::env::temp_dir() }, Policy::default());
        assert!(!perms.operation(request(), cancel()).await);
    }
}
