//! `construct gate`: the hidden command the learning-gate eval drives
//! (`bench/jev/eval.py`). It reads JSON lines on stdin and prints one JSON
//! line per input, so an eval is a pipe.

use anyhow::Result;
use construct_core::config::Config;
use construct_core::learn;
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
