//! Approvals for frozen developer operations. Session grants compare the full
//! request, including executable, working directory and input, rather than a
//! command name or an operation kind. They never widen the shell sandbox.

use super::perms::{UNSANDBOXED, raced, tier2::Tier2};
use super::persist;
use super::rules::RuleOutcome;
use super::{OperationAsk, Perms, Request, Verdict};
use crate::event::Event;
use tokio::sync::watch;

impl Perms {
    /// Authorize an operation. Exact-plan asks reuse a session grant only for
    /// the identical request; scoped asks (`grant_key`) reuse grants for that
    /// key (and persist to `[github] allow` when `persist` is set); `once_only`
    /// asks never reuse or store a grant.
    pub async fn operation(&self, req: OperationAsk, cancel: watch::Receiver<bool>) -> bool {
        let (mut source, mut reason) = (None, None);
        let rule = self.rules.lock().unwrap_or_else(|e| e.into_inner()).check_operation(&req.operation, &req.scope);
        if let Some((outcome, rule)) = rule {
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
                RuleOutcome::Allow if !req.once_only => {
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
                RuleOutcome::Allow | RuleOutcome::Ask => {
                    source = Some(outcome.source().into());
                    reason = Some(rule);
                }
            }
        }
        let granted = if req.once_only {
            false
        } else if let Some(key) = &req.grant_key {
            self.has_operation_grant(key, &req.operation, &req.scope)
        } else {
            self.operations.lock().unwrap_or_else(|e| e.into_inner()).contains(&req)
        };
        // Never let Tier 2 auto-approve persistent wake writes, executable script
        // approvals (ADR 0079), dangerous `once_only` operations (#496), or
        // running without a sandbox (ADR 0087).
        let jev_eligible = !granted
            && !req.once_only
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
        let verdict = match verdict {
            Verdict::Session | Verdict::Always if req.once_only => Verdict::Deny,
            Verdict::Always if !(req.persist && req.grant_key.is_some()) => Verdict::Deny,
            other => other,
        };
        if matches!(verdict, Verdict::Session | Verdict::Always) && !granted {
            if let Some(key) = &req.grant_key {
                self.remember_operation_grant(key);
                if verdict == Verdict::Always
                    && let Err(e) = persist::allow_github(&self.paths, key)
                {
                    self.record(Event::Error { message: format!("couldn't save {key} to config.toml: {e:#}") });
                }
            } else {
                self.operations.lock().unwrap_or_else(|e| e.into_inner()).push(req.clone());
            }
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

    /// Whether a scoped grant key (e.g. `"gh:write:owner/repo"` or `"push:owner/repo"`)
    /// is already authorized for this session or in `[github] allow`, without prompting.
    pub fn has_scoped_operation_grant(&self, grant_key: &str, operation: &str, scope: &str) -> bool {
        self.has_operation_grant(grant_key, operation, scope)
    }

    fn has_operation_grant(&self, grant_key: &str, operation: &str, scope: &str) -> bool {
        let grants = self.operation_grants.lock().unwrap_or_else(|e| e.into_inner());
        grants.iter().any(|g| matches_operation_grant(g, grant_key, operation, scope))
    }

    fn remember_operation_grant(&self, grant_key: &str) {
        let mut grants = self.operation_grants.lock().unwrap_or_else(|e| e.into_inner());
        if !grants.iter().any(|g| g.eq_ignore_ascii_case(grant_key)) {
            grants.push(grant_key.to_string());
        }
    }
}

fn matches_operation_grant(rule: &str, grant_key: &str, operation: &str, scope: &str) -> bool {
    if rule == "*" || rule.eq_ignore_ascii_case(grant_key) || rule.eq_ignore_ascii_case(operation) {
        return true;
    }
    if let Some(prefix) = rule.strip_suffix(":*")
        && grant_key.len() > prefix.len()
        && grant_key.get(..prefix.len()).is_some_and(|p| p.eq_ignore_ascii_case(prefix))
        && grant_key.as_bytes().get(prefix.len()) == Some(&b':')
    {
        return true;
    }
    // Branch-pattern push grants: `push:feature/*` or `push:owner/repo:feature/*`.
    if operation.eq_ignore_ascii_case("git:push")
        && let Some(pat) = rule.strip_prefix("push:")
        && let Some((_, branch)) = scope.split_once(':')
    {
        let target = if pat.contains(':') { scope } else { branch };
        if let Ok(glob) = globset::GlobBuilder::new(pat).case_insensitive(true).build() {
            return glob.compile_matcher().is_match(target);
        }
    }
    false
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
            ..Default::default()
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

    #[tokio::test]
    async fn scoped_grant_covers_future_writes_and_persists_on_always() {
        let dir = std::env::temp_dir().join(format!("construct-op-scoped-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = Paths { home: dir.clone() };
        let perms = Perms::new(&paths, Policy::default());
        let answers =
            Arc::new(Answers { values: Mutex::new(VecDeque::from([Verdict::Always])), requests: Mutex::new(vec![]) });
        perms.set_ask(answers.clone());
        let ask_one = OperationAsk {
            operation: "gh:pr_create".into(),
            scope: "owner/repo".into(),
            detail: "gh pr create --title First".into(),
            grant_key: Some("gh:write:owner/repo".into()),
            persist: true,
            ..Default::default()
        };
        let ask_two = OperationAsk { detail: "gh pr create --title Second".into(), ..ask_one.clone() };
        assert!(perms.operation(ask_one, cancel()).await);
        assert!(perms.operation(ask_two, cancel()).await);
        assert_eq!(answers.requests.lock().unwrap().len(), 1, "second write reused scoped grant");
        let saved = std::fs::read_to_string(paths.config()).unwrap();
        assert!(saved.contains("gh:write:owner/repo"), "{saved}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn once_only_operation_never_reuses_grants() {
        let (perms, answers) = setup(&[Verdict::Once, Verdict::Session]);
        let dangerous = OperationAsk {
            operation: "gh:repo_delete".into(),
            scope: "owner/repo".into(),
            detail: "gh repo delete owner/repo".into(),
            grant_key: Some("gh:write:owner/repo".into()),
            once_only: true,
            ..Default::default()
        };
        assert_eq!(Request::Operation(dangerous.clone()).offers(), vec![Verdict::Once, Verdict::Deny]);
        assert!(perms.operation(dangerous.clone(), cancel()).await);
        // A Session verdict on a once_only ask is rejected defensively.
        assert!(!perms.operation(dangerous, cancel()).await);
        assert_eq!(answers.requests.lock().unwrap().len(), 2);
    }

    #[test]
    fn branch_pattern_push_grants_match_glob_and_respect_repo() {
        assert!(matches_operation_grant("push:feature/*", "push:owner/repo", "git:push", "owner/repo:feature/foo"));
        assert!(!matches_operation_grant("push:feature/*", "push:owner/repo", "git:push", "owner/repo:main"));
        assert!(matches_operation_grant(
            "push:owner/repo:feature/*",
            "push:owner/repo",
            "git:push",
            "owner/repo:feature/bar"
        ));
        assert!(!matches_operation_grant(
            "push:other/repo:feature/*",
            "push:owner/repo",
            "git:push",
            "owner/repo:feature/bar"
        ));
        assert!(matches_operation_grant("push:owner/repo", "push:owner/repo", "git:push", "owner/repo:any"));
    }
}
