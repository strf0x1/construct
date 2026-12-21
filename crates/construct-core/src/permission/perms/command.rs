//! Pre-exec shell command gating on `Perms` (#451): combines deterministic
//! `[permissions]` shell rules with the 3-bucket risk analyzer (`risk::analyze`),
//! session `PermissionMode` (`default` / `auto` / `strict`), and optional Tier 2
//! Jev classification on Bucket 3 (`Gray`) commands.

use super::super::risk::{Bucket, analyze};
use super::super::rules::RuleOutcome;
use super::super::{CommandAsk, Request, Verdict};
use super::tier2::Tier2;
use super::{Perms, raced};
use crate::config::PermissionMode;
use crate::event::Event;
use std::path::Path;
use tokio::sync::watch;

impl Perms {
    /// Gate a shell command before spawning. Returns `Ok(())` when allowed or
    /// `Err(prose)` when denied or cancelled.
    pub async fn command(&self, command: &str, cwd: &Path, cancel: watch::Receiver<bool>) -> Result<(), String> {
        let trimmed = command.trim();
        let cwd_str = cwd.display().to_string();
        let mut is_gray = false;
        let shell_rule = self.rules.lock().unwrap_or_else(|e| e.into_inner()).check_shell(trimmed);
        let (bucket, mut source, mut reason) = if let Some((outcome, rule)) = shell_rule {
            match outcome {
                RuleOutcome::Deny => {
                    self.record_cmd(trimmed, "auto_deny", Some(outcome.source()), Some(rule.clone()));
                    return Err(format!(
                        "[permissions: not run. Command blocked by [permissions] deny rule ({rule}).]"
                    ));
                }
                RuleOutcome::Allow => {
                    self.record_cmd(trimmed, "auto_allow", Some(outcome.source()), Some(rule));
                    return Ok(());
                }
                RuleOutcome::Ask => ("rule", outcome.source().to_string(), format!("matched ask rule: {rule}")),
            }
        } else {
            let risk = analyze(trimmed);
            let mode = self.mode();
            is_gray = risk.bucket == Bucket::Gray;
            let needs_gate = match risk.bucket {
                Bucket::Safe => false,
                Bucket::Ordinary => mode == PermissionMode::Strict,
                Bucket::Gray => matches!(mode, PermissionMode::Auto | PermissionMode::Strict),
                Bucket::Catastrophic => true,
            };
            if !needs_gate {
                if is_gray {
                    let ctx = self.action_context(self.tools.shell, trimmed, vec![], Some(&cwd_str), &risk.reason);
                    self.spawn_shadow(ctx, "auto_allow");
                }
                return Ok(());
            }
            let src = match risk.bucket {
                Bucket::Catastrophic => "risk:catastrophic",
                Bucket::Gray => "risk:gray",
                Bucket::Ordinary => "mode:strict",
                Bucket::Safe => "risk:safe",
            };
            (risk.bucket.label(), src.to_string(), risk.reason)
        };

        // Reuse an exact session-level command approval.
        if self.commands.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|c| c == trimmed) {
            return Ok(());
        }

        // Bucket 3 (`Gray`) only: Tier 2 Jev classifier (never runs on Catastrophic or explicit rules).
        let shadow_ctx =
            is_gray.then(|| self.action_context(self.tools.shell, trimmed, vec![], Some(&cwd_str), &reason));
        let mut escalated = false;
        if let Some(ctx) = shadow_ctx.as_ref() {
            match self.classify_bucket3(ctx, true).await {
                Tier2::Skip => {}
                Tier2::AutoAllow { source: s, reason: r } => {
                    self.record_cmd(trimmed, "auto_allow", Some(&s), Some(r));
                    return Ok(());
                }
                Tier2::FailClosed { source: s, reason: r, escalated: esc } => {
                    source = s;
                    reason = r;
                    escalated = esc;
                }
            }
        }

        let ask = self.asker();
        if !ask.interactive() {
            let decision = if escalated { "escalated" } else { "auto_deny" };
            self.record_cmd(trimmed, decision, Some(&source), Some(reason.clone()));
            if let Some(ctx) = shadow_ctx {
                self.spawn_shadow(ctx, "headless_deny");
            }
            return Err(if escalated {
                format!(
                    "[permissions: not run. {reason}. Stop retrying risky commands this turn and ask the user for guidance.]"
                )
            } else {
                format!(
                    "[permissions: not run. Flagged as {bucket} ({reason}); cannot prompt in a headless run. To allow explicitly, add a shell rule to [permissions] allow in config.toml.]"
                )
            });
        }

        let req = CommandAsk {
            command: trimmed.to_string(),
            reason: reason.clone(),
            bucket: bucket.to_string(),
            cwd: cwd_str,
        };
        let decision = raced(ask.ask(Request::Command(req)), cancel).await;
        let verdict = if decision.verdict == Verdict::Always { Verdict::Deny } else { decision.verdict };
        if verdict == Verdict::Session {
            self.commands.lock().unwrap_or_else(|e| e.into_inner()).push(trimmed.to_string());
        }
        self.record_cmd(trimmed, verdict.word(), Some(&source), Some(reason.clone()));
        if let Some(ctx) = shadow_ctx {
            self.spawn_shadow(ctx, verdict.word());
        }
        match verdict {
            Verdict::Once | Verdict::Session => Ok(()),
            Verdict::Cancel => Err("[interrupted before the command ran]".into()),
            Verdict::Deny | Verdict::Always => {
                Err(format!("[permissions: not run. Flagged as {bucket} ({reason}); the user was asked and declined.]"))
            }
        }
    }

    fn record_cmd(&self, command: &str, decision: &str, source: Option<&str>, reason: Option<String>) {
        self.record(Event::Access {
            agent: String::new(),
            tool: self.tools.shell.into(),
            access: "execute".into(),
            paths: vec![command.to_string()],
            decision: decision.into(),
            source: source.map(str::to_string),
            reason,
        });
    }
}
