//! Pre-exec shell command gating on `Perms` (#451): combines deterministic
//! `[permissions]` shell rules with the 3-bucket risk analyzer (`risk::analyze`)
//! and session `PermissionMode` (`default` / `auto` / `strict`), prompting via
//! `Request::Command` when required or failing closed in headless runs.

use super::super::risk::{Bucket, analyze};
use super::super::rules::RuleOutcome;
use super::super::{CommandAsk, Request, Verdict};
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
        let (bucket, source, reason) = if let Some((outcome, rule)) = self.rules.check_shell(trimmed) {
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
                RuleOutcome::Ask => ("rule", outcome.source(), format!("matched ask rule: {rule}")),
            }
        } else {
            let risk = analyze(trimmed);
            let mode = self.mode();
            let needs_gate = match risk.bucket {
                Bucket::Safe => false,
                Bucket::Ordinary => mode == PermissionMode::Strict,
                Bucket::Gray => matches!(mode, PermissionMode::Auto | PermissionMode::Strict),
                Bucket::Catastrophic => true,
            };
            if !needs_gate {
                return Ok(());
            }
            let src = match risk.bucket {
                Bucket::Catastrophic => "risk:catastrophic",
                Bucket::Gray => "risk:gray",
                Bucket::Ordinary => "mode:strict",
                Bucket::Safe => "risk:safe",
            };
            (risk.bucket.label(), src, risk.reason)
        };

        // Reuse an exact session-level command approval.
        if self.commands.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|c| c == trimmed) {
            return Ok(());
        }

        let ask = self.asker();
        if !ask.interactive() {
            self.record_cmd(trimmed, "auto_deny", Some(source), Some(reason.clone()));
            return Err(format!(
                "[permissions: not run. Flagged as {bucket} ({reason}); cannot prompt in a headless run. To allow explicitly, add a shell rule to [permissions] allow in config.toml.]"
            ));
        }

        let req = CommandAsk {
            command: trimmed.to_string(),
            reason: reason.clone(),
            bucket: bucket.to_string(),
            cwd: cwd.display().to_string(),
        };
        let decision = raced(ask.ask(Request::Command(req)), cancel).await;
        let verdict = if decision.verdict == Verdict::Always { Verdict::Deny } else { decision.verdict };
        if verdict == Verdict::Session {
            self.commands.lock().unwrap_or_else(|e| e.into_inner()).push(trimmed.to_string());
        }
        self.record_cmd(trimmed, verdict.word(), Some(source), Some(reason.clone()));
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
