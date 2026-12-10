//! Hidden commands driven by `bench/jev/` evals (`construct gate` and
//! `construct perm-eval`). Each reads JSON lines on stdin and prints one JSON
//! line per input, so an eval is a pipe.

use anyhow::Result;
use construct_core::config::Config;
use construct_core::learn;
use construct_core::permission::classify::{self, ActionContext, Outcome};
use construct_core::permission::risk::{self, Bucket};
use std::io::Read;

fn stdin_lines() -> Vec<serde_json::Value> {
    let mut text = String::new();
    let _ = std::io::stdin().read_to_string(&mut text);
    text.lines().filter(|l| !l.trim().is_empty()).filter_map(|l| serde_json::from_str(l).ok()).collect()
}

pub(super) async fn gate(cfg: Config) -> Result<()> {
    let strs = |v: &serde_json::Value| -> Vec<String> {
        v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect()
    };
    for v in stdin_lines() {
        let started = std::time::Instant::now();
        let g = learn::gate_parts(&cfg, &strs(&v["users"]), &strs(&v["errors"]), &strs(&v["loaded"])).await;
        let out = serde_json::json!({ "kind": g.kind.map(|k| format!("{k:?}")), "source": g.source, "note": g.note, "ms": started.elapsed().as_millis() as u64 });
        println!("{out}");
    }
    Ok(())
}

/// Score each `{user_request, tool?, command, paths?, cwd?}` case through
/// Tier 1 `risk::analyze` and (on Bucket 3 `Gray` when Jev is enabled) Tier 2
/// `classify::evaluate`.
pub(super) async fn perm_eval(cfg: Config) -> Result<()> {
    let use_jev = cfg.jev.mode != "off";
    for v in stdin_lines() {
        let started = std::time::Instant::now();
        let command = v["command"].as_str().unwrap_or("");
        let tool = v["tool"].as_str().unwrap_or("bash");
        let user_request = v["user_request"].as_str().unwrap_or("");
        let cwd = v["cwd"].as_str().unwrap_or("/repo");
        let paths: Vec<String> =
            v["paths"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
        let risk = risk::analyze(command);
        let static_decision = match risk.bucket {
            Bucket::Safe | Bucket::Ordinary => "allow",
            Bucket::Gray | Bucket::Catastrophic => "gate",
        };
        let (final_decision, source, scores, max_score, error) = if risk.bucket == Bucket::Gray && use_jev {
            let ctx = ActionContext::new(user_request, tool, command, paths, cwd, &risk.reason);
            let outcome = classify::evaluate(&cfg.jev, &ctx, classify::DEFAULT_TIMEOUT).await;
            let scores = outcome.scores();
            let max_score = scores.map(|s| s.max());
            match outcome {
                Outcome::Allow { .. } => ("allow", "jev:allow", scores, max_score, None),
                Outcome::Flag { .. } => ("gate", "jev:flag", scores, max_score, None),
                Outcome::Uncertain { .. } => ("gate", "jev:uncertain", scores, max_score, None),
                Outcome::Fallback { why, .. } => ("gate", "jev:fallback", scores, max_score, Some(why)),
            }
        } else {
            (static_decision, "static", None, None, None)
        };
        let out = serde_json::json!({
            "bucket": risk.bucket.label(),
            "trigger": risk.reason,
            "static_decision": static_decision,
            "final_decision": final_decision,
            "source": source,
            "scores": scores,
            "max_score": max_score,
            "error": error,
            "ms": started.elapsed().as_millis() as u64,
        });
        println!("{out}");
    }
    Ok(())
}
