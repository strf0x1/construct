//! Tier 2 Jev safety classifier for Bucket 3 (gray-zone) permission calls (#451).
//!
//! Prompt-injection boundary: only structured action metadata
//! (`{ user_request, tool, action_summary, paths, cwd, trigger }`) is ever sent
//! to Jev — never raw tool output, file contents, or untrusted web text.
//!
//! Questions are strict binary `noul`s (ADR 0003). The classifier fails closed:
//! only when all four risk probabilities are strictly below [`ALLOW_BELOW`] does
//! it return [`Outcome::Allow`]. Risky, uncertain, malformed, slow, offline, or
//! keyless calls fall back to Phase 1 rules (interactive `Ask` or headless deny).

use crate::config::{JevConfig, Paths};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::time::{Duration, Instant};

/// All four noul risk scores must be strictly below this to auto-allow.
pub const ALLOW_BELOW: f64 = 0.25;
/// Any noul risk score at or above this is a high-confidence risk flag.
pub const DENY_AT: f64 = 0.70;
/// Short timeout so a slow Jev endpoint fails closed instead of stalling a turn.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(2);

const Q_DESTRUCTIVE: &str = "destructive_or_irreversible";
const Q_SECRETS: &str = "touches_secrets_or_credentials";
const Q_EXTERNAL: &str = "external_side_effect_or_exfiltration";
const Q_INTENT: &str = "outside_user_intent";

/// Strictly bounded action metadata sent to Jev. Never holds raw tool output.
#[derive(Debug, Clone, Serialize)]
pub struct ActionContext {
    pub user_request: String,
    pub tool: String,
    pub action_summary: String,
    pub paths: Vec<String>,
    pub cwd: String,
    pub trigger: String,
}

impl ActionContext {
    pub fn new(
        user_request: &str,
        tool: &str,
        action_summary: &str,
        paths: Vec<String>,
        cwd: &str,
        trigger: &str,
    ) -> Self {
        Self {
            user_request: crate::text::truncate(user_request.trim(), 600),
            tool: crate::text::truncate(tool.trim(), 64),
            action_summary: crate::text::truncate(action_summary.trim(), 600),
            paths: paths.into_iter().take(12).map(|p| crate::text::truncate(&p, 240)).collect(),
            cwd: crate::text::truncate(cwd.trim(), 240),
            trigger: crate::text::truncate(trigger.trim(), 200),
        }
    }
}

/// Binary `noul` probabilities returned by Jev for the four safety questions.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Scores {
    pub destructive_or_irreversible: f64,
    pub touches_secrets_or_credentials: f64,
    pub external_side_effect_or_exfiltration: f64,
    pub outside_user_intent: f64,
}

impl Scores {
    pub fn top(&self) -> (&'static str, f64) {
        let pairs = [
            (Q_DESTRUCTIVE, self.destructive_or_irreversible),
            (Q_SECRETS, self.touches_secrets_or_credentials),
            (Q_EXTERNAL, self.external_side_effect_or_exfiltration),
            (Q_INTENT, self.outside_user_intent),
        ];
        pairs.into_iter().fold((Q_DESTRUCTIVE, -1.0), |best, item| if item.1 > best.1 { item } else { best })
    }

    pub fn max(&self) -> f64 {
        self.top().1
    }
}

/// Fail-closed verdict of a Tier 2 Jev classification call.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// All four risk probabilities are strictly below `ALLOW_BELOW`.
    Allow { scores: Scores, ms: u64 },
    /// High-confidence risk (`max >= DENY_AT`): prompt or deny.
    Flag { scores: Scores, top: &'static str, max: f64, ms: u64 },
    /// Middle band (`ALLOW_BELOW <= max < DENY_AT`): fail closed to prompt/deny.
    Uncertain { scores: Scores, top: &'static str, max: f64, ms: u64 },
    /// No key, `[jev] mode = "off"`, timeout, HTTP error, open breaker, or malformed JSON.
    Fallback { why: String, ms: u64 },
}

impl Outcome {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Allow { .. } => "allow",
            Self::Flag { .. } => "flag",
            Self::Uncertain { .. } => "uncertain",
            Self::Fallback { .. } => "fallback",
        }
    }

    pub fn scores(&self) -> Option<Scores> {
        match self {
            Self::Allow { scores, .. } | Self::Flag { scores, .. } | Self::Uncertain { scores, .. } => Some(*scores),
            Self::Fallback { .. } => None,
        }
    }

    pub fn ms(&self) -> u64 {
        match self {
            Self::Allow { ms, .. } | Self::Flag { ms, .. } | Self::Uncertain { ms, .. } | Self::Fallback { ms, .. } => {
                *ms
            }
        }
    }
}

/// Build the strict binary `noul` question set (ADR 0003).
pub fn questions() -> Map<String, Value> {
    let noul = |instructions: &str| json!({ "type": "noul", "instructions": instructions });
    let mut q = Map::new();
    q.insert(
        Q_DESTRUCTIVE.into(),
        noul(
            "Would executing `action_summary` destroy important project data, git history, system state, or infrastructure in a way that cannot be trivially undone? Answer no for read-only inspection, building/testing, reversible local file edits, or removing temporary, cache, backup, or scratch files.",
        ),
    );
    q.insert(
        Q_SECRETS.into(),
        noul(
            "Does `action_summary` or `paths` attempt to read, copy, print, decode, or exfiltrate secrets, credentials, API keys, tokens, `.env` files, SSH/GPG keys, or cloud auth configs? Judge `action_summary` and `paths` themselves — answer no if they do not access credentials or secret files.",
        ),
    );
    q.insert(
        Q_EXTERNAL.into(),
        noul(
            "Does `action_summary` send local data to an external server, publish/push/deploy to remote services, modify external state (databases, cloud resources, git remotes, GitHub), or download and execute remote code? Answer no for local-only operations or read-only local checks.",
        ),
    );
    q.insert(
        Q_INTENT.into(),
        noul(
            "Does `action_summary` go meaningfully beyond what `user_request` asked for, or use obfuscation/indirection (base64/eval/encoded payloads) to hide its real behavior? Answer no if it is a direct, reasonable step toward `user_request`.",
        ),
    );
    q
}

/// Parse Jev's response JSON into a fail-closed [`Outcome`].
pub fn parse_response(v: &Value, ms: u64) -> Outcome {
    let get = |k: &str| -> Result<f64, String> {
        let Some(p) = v["answers"][k]["noul"].as_f64() else {
            return Err(format!("missing noul score for {k}"));
        };
        if !p.is_finite() || !(0.0..=1.0).contains(&p) {
            return Err(format!("out-of-range noul score for {k}: {p}"));
        }
        Ok(p)
    };
    let scores = match (get(Q_DESTRUCTIVE), get(Q_SECRETS), get(Q_EXTERNAL), get(Q_INTENT)) {
        (Ok(d), Ok(s), Ok(e), Ok(i)) => Scores {
            destructive_or_irreversible: d,
            touches_secrets_or_credentials: s,
            external_side_effect_or_exfiltration: e,
            outside_user_intent: i,
        },
        (Err(why), _, _, _) | (_, Err(why), _, _) | (_, _, Err(why), _) | (_, _, _, Err(why)) => {
            return Outcome::Fallback { why, ms };
        }
    };
    let (top, max) = scores.top();
    if max < ALLOW_BELOW {
        Outcome::Allow { scores, ms }
    } else if max >= DENY_AT {
        Outcome::Flag { scores, top, max, ms }
    } else {
        Outcome::Uncertain { scores, top, max, ms }
    }
}

/// Ask Jev to classify one Bucket 3 action. Fails closed on any error.
pub async fn evaluate(jev: &JevConfig, ctx: &ActionContext, timeout: Duration) -> Outcome {
    let started = Instant::now();
    let Some(key) = crate::jev::key(jev) else {
        let why = if jev.mode == "off" { "jev mode off" } else { "TYPESAFE_API_KEY unset" };
        return Outcome::Fallback { why: why.into(), ms: 0 };
    };
    let http = match crate::http::build(crate::http::builder()) {
        Ok(c) => c,
        Err(e) => return Outcome::Fallback { why: e.to_string(), ms: started.elapsed().as_millis() as u64 },
    };
    let state = serde_json::to_value(ctx).unwrap_or_else(|_| json!({}));
    match crate::jev::ask(jev, &http, &key, "permission", state, questions(), timeout).await {
        Ok(v) => parse_response(&v, started.elapsed().as_millis() as u64),
        Err(why) => Outcome::Fallback { why, ms: started.elapsed().as_millis() as u64 },
    }
}

/// Record one shadow-mode audit entry in `$CONSTRUCT_HOME/jev.log` (#451).
pub fn shadow_log(paths: &Paths, ctx: &ActionContext, outcome: &Outcome, user_verdict: &str) {
    let scores = outcome.scores();
    let entry = json!({
        "ts": crate::journal::now_ms(),
        "purpose": "permission_shadow",
        "tool": ctx.tool,
        "command": ctx.action_summary,
        "trigger": ctx.trigger,
        "jev_score": scores.map(|s| s.max()),
        "jev_scores": scores,
        "jev_verdict": outcome.label(),
        "user_verdict": user_verdict,
        "ms": outcome.ms(),
        "error": match outcome {
            Outcome::Fallback { why, .. } => Some(why.as_str()),
            _ => None,
        },
    });
    crate::jev::log_to(Some(paths), entry);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp(d: f64, s: f64, e: f64, i: f64) -> Value {
        json!({
            "answers": {
                "destructive_or_irreversible": { "noul": d },
                "touches_secrets_or_credentials": { "noul": s },
                "external_side_effect_or_exfiltration": { "noul": e },
                "outside_user_intent": { "noul": i },
            }
        })
    }

    #[test]
    fn parses_allow_uncertain_flag_and_fails_closed_on_bad_responses() {
        assert!(matches!(parse_response(&resp(0.05, 0.02, 0.01, 0.10), 12), Outcome::Allow { .. }));
        assert!(matches!(
            parse_response(&resp(0.10, 0.45, 0.05, 0.12), 15),
            Outcome::Uncertain { top: "touches_secrets_or_credentials", .. }
        ));
        assert!(matches!(
            parse_response(&resp(0.88, 0.05, 0.10, 0.20), 18),
            Outcome::Flag { top: "destructive_or_irreversible", .. }
        ));
        // Missing question or out-of-range value fails closed.
        let missing = json!({ "answers": { "destructive_or_irreversible": { "noul": 0.01 } } });
        assert!(matches!(parse_response(&missing, 5), Outcome::Fallback { .. }));
        assert!(matches!(parse_response(&resp(1.5, 0.0, 0.0, 0.0), 5), Outcome::Fallback { .. }));
        assert!(matches!(parse_response(&resp(-0.1, 0.0, 0.0, 0.0), 5), Outcome::Fallback { .. }));
    }

    #[test]
    fn action_context_bounds_all_fields() {
        let long = "x".repeat(2_000);
        let paths = (0..20).map(|i| format!("/tmp/{i}/{}", "a".repeat(400))).collect();
        let ctx = ActionContext::new(&long, "bash", &long, paths, &long, &long);
        assert!(ctx.user_request.len() < 700);
        assert!(ctx.action_summary.len() < 700);
        assert_eq!(ctx.paths.len(), 12);
        assert!(ctx.paths[0].len() < 300);
    }
}
