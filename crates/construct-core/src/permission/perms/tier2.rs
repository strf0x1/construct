//! Tier 2 Jev classification glue on `Perms` (#451): enforces the per-turn
//! denial/escalation cap in `enforce` mode and spawns non-blocking audit tasks
//! in `shadow` mode. Only invoked on Bucket 3 (gray-zone) calls.

use super::super::classify::{self, ActionContext, Outcome};
use super::Perms;
use crate::config::{ClassifierMode, PermissionMode};

/// Decision returned by Tier 2 classification on a Bucket 3 call.
pub(in crate::permission) enum Tier2 {
    /// Tier 2 enforcing classifier did not run (mode != Auto or classifier != Enforce).
    Skip,
    /// High-confidence benign: auto-allow without prompting.
    AutoAllow { source: String, reason: String },
    /// Flagged, uncertain, fallback, or per-turn denial cap reached: fail closed
    /// to interactive `Ask` (or headless deny/escalate).
    FailClosed { source: String, reason: String, escalated: bool },
}

impl Perms {
    /// Build a bounded `ActionContext` using this turn's user request and cwd.
    pub(in crate::permission) fn action_context(
        &self,
        tool: &str,
        action_summary: &str,
        paths: Vec<String>,
        cwd_override: Option<&str>,
        trigger: &str,
    ) -> ActionContext {
        let turn = self.turn.lock().unwrap_or_else(|e| e.into_inner());
        let cwd = cwd_override.unwrap_or(&turn.cwd);
        ActionContext::new(&turn.user_request, tool, action_summary, paths, cwd, trigger)
    }

    /// Run Tier 2 Jev classification in `enforce` mode (`auto` mode + Bucket 3
    /// only). Respects the per-turn denial cap and always fails closed.
    pub(in crate::permission) async fn classify_bucket3(&self, ctx: &ActionContext, eligible: bool) -> Tier2 {
        if !eligible || self.classifier != ClassifierMode::Enforce || self.mode() != PermissionMode::Auto {
            return Tier2::Skip;
        }
        {
            let turn = self.turn.lock().unwrap_or_else(|e| e.into_inner());
            if turn.classifier_denials >= self.classifier_max_denials {
                return Tier2::FailClosed {
                    source: "jev:escalated".into(),
                    reason: format!(
                        "{} (classifier denial cap {} reached this turn; escalating to user)",
                        ctx.trigger, self.classifier_max_denials
                    ),
                    escalated: true,
                };
            }
        }
        let Some(jev) = self.jev.as_ref() else {
            return Tier2::FailClosed {
                source: "jev:fallback".into(),
                reason: format!("{} (jev fallback: unconfigured)", ctx.trigger),
                escalated: false,
            };
        };
        match classify::evaluate(jev, ctx, classify::DEFAULT_TIMEOUT).await {
            Outcome::Allow { scores, .. } => {
                Tier2::AutoAllow { source: "jev:allow".into(), reason: format!("jev safe (max={:.2})", scores.max()) }
            }
            Outcome::Flag { top, max, .. } => {
                self.note_classifier_denial();
                Tier2::FailClosed {
                    source: "jev:flag".into(),
                    reason: format!("{} (jev {top}={max:.2})", ctx.trigger),
                    escalated: false,
                }
            }
            Outcome::Uncertain { top, max, .. } => {
                self.note_classifier_denial();
                Tier2::FailClosed {
                    source: "jev:uncertain".into(),
                    reason: format!("{} (jev uncertain: {top}={max:.2})", ctx.trigger),
                    escalated: false,
                }
            }
            Outcome::Fallback { why, .. } => Tier2::FailClosed {
                source: "jev:fallback".into(),
                reason: format!("{} (jev fallback: {why})", ctx.trigger),
                escalated: false,
            },
        }
    }

    fn note_classifier_denial(&self) {
        let mut turn = self.turn.lock().unwrap_or_else(|e| e.into_inner());
        turn.classifier_denials = turn.classifier_denials.saturating_add(1);
    }

    /// In `shadow` mode, asynchronously classify `ctx` with zero blocking
    /// latency and append the audit entry to `$CONSTRUCT_HOME/jev.log`.
    pub(in crate::permission) fn spawn_shadow(&self, ctx: ActionContext, user_verdict: &str) {
        if self.classifier != ClassifierMode::Shadow {
            return;
        }
        let Some(jev) = self.jev.clone() else { return };
        let paths = self.paths.clone();
        let verdict = user_verdict.to_string();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let outcome = classify::evaluate(&jev, &ctx, classify::DEFAULT_TIMEOUT).await;
                classify::shadow_log(&paths, &ctx, &outcome, &verdict);
            });
        }
    }
}
