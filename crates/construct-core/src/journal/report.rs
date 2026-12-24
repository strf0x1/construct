//! The single pure usage report over a session's journal entries: spend by
//! model, cache hit rate and drops, repeated tool calls and sequences, and
//! the composition of the last request. Shared by `journal_query`
//! (`report: "usage"`), future learner passes, and tests; it reads only
//! the `Entry` slice it is given and never touches the database.

use super::Entry;
use crate::event::Event;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct UsageReport {
    pub session_id: Option<String>,
    pub by_model: Vec<ModelSpend>,
    pub summary_calls: u64,
    pub summary_prompt_tokens: u64,
    pub summary_completion_tokens: u64,
    pub summary_cost: Option<f64>,
    pub cache: CacheStats,
    pub repeated_calls: Vec<RepeatedCall>,
    pub repeated_sequences: Vec<RepeatedSequence>,
    pub context: ContextComposition,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ModelSpend {
    pub model: String,
    pub requests: u64,
    pub prompt_tokens: u64,
    pub cached_tokens: u64,
    pub cache_write_tokens: u64,
    pub completion_tokens: u64,
    pub cost: Option<f64>,
    pub cached_share: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CacheStats {
    pub requests: u64,
    pub prompt_tokens: u64,
    pub cached_tokens: u64,
    pub overall_share: f64,
    pub drops: Vec<CacheDrop>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CacheDrop {
    pub call_index: usize,
    pub seq: i64,
    pub model: String,
    pub prompt_tokens: u64,
    pub cached_tokens: u64,
    pub prev_share: f64,
    pub share: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RepeatedCall {
    pub tool: String,
    pub args: String,
    pub count: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RepeatedSequence {
    pub tools: Vec<String>,
    pub count: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ContextComposition {
    pub last_request_bytes: Option<u64>,
    pub n_tools: Option<u64>,
    pub system_bytes: usize,
    pub summary_bytes: usize,
    pub history_bytes: usize,
    pub tool_result_bytes: usize,
    pub tools_estimated_bytes: Option<u64>,
}

fn canonical(args: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(args) {
        Ok(v) => serde_json::to_string(&sort_value(v)).unwrap_or_else(|_| args.trim().to_string()),
        Err(_) => args.trim().to_string(),
    }
}

fn sort_value(v: serde_json::Value) -> serde_json::Value {
    match v {
        serde_json::Value::Object(map) => {
            let mut sorted: BTreeMap<String, serde_json::Value> = BTreeMap::new();
            for (k, val) in map {
                sorted.insert(k, sort_value(val));
            }
            serde_json::Value::Object(serde_json::Map::from_iter(sorted))
        }
        serde_json::Value::Array(items) => serde_json::Value::Array(items.into_iter().map(sort_value).collect()),
        other => other,
    }
}

pub fn usage_report(session_id: Option<String>, entries: &[Entry]) -> UsageReport {
    let mut active = String::new();
    let mut by_map: BTreeMap<String, ModelSpend> = BTreeMap::new();
    let mut summary_calls = 0u64;
    let mut summary_prompt_tokens = 0u64;
    let mut summary_completion_tokens = 0u64;
    let mut summary_cost: Option<f64> = None;
    let mut cache_requests = 0u64;
    let mut cache_prompt = 0u64;
    let mut cache_cached = 0u64;
    let mut drops = Vec::new();
    let mut prev_share: Option<f64> = None;
    let mut call_index = 0usize;
    let mut calls: Vec<(String, String)> = Vec::new();
    let mut tool_names: Vec<String> = Vec::new();

    for e in entries {
        match &e.event {
            Event::Head { model, .. } => active = model.clone(),
            Event::Model(s) => active = s.model.clone(),
            Event::Usage { prompt, completion, cached, cache_write, cost, served } => {
                call_index += 1;
                let model = served.as_deref().filter(|s| !s.is_empty()).unwrap_or(active.as_str());
                let model = if model.is_empty() { "unknown" } else { model };
                let spend = by_map
                    .entry(model.to_string())
                    .or_insert_with(|| ModelSpend { model: model.to_string(), ..Default::default() });
                spend.requests += 1;
                spend.prompt_tokens += prompt;
                spend.cached_tokens += cached;
                spend.cache_write_tokens += cache_write;
                spend.completion_tokens += completion;
                if let (Some(a), Some(b)) = (spend.cost, *cost) {
                    spend.cost = Some(a + b);
                } else if spend.cost.is_none() {
                    spend.cost = *cost;
                }
                cache_requests += 1;
                cache_prompt += prompt;
                cache_cached += cached;
                if *prompt > 0 {
                    let share = *cached as f64 / *prompt as f64;
                    if let Some(prev) = prev_share
                        && prev >= 0.25
                        && share + 0.15 < prev
                    {
                        drops.push(CacheDrop {
                            call_index,
                            seq: e.seq,
                            model: model.to_string(),
                            prompt_tokens: *prompt,
                            cached_tokens: *cached,
                            prev_share: prev,
                            share,
                        });
                    }
                    prev_share = Some(share);
                }
            }
            Event::Compacted { summary_prompt, summary_completion, summary_cost: sc, .. } => {
                if summary_prompt + summary_completion > 0 {
                    summary_calls += 1;
                    summary_prompt_tokens += summary_prompt;
                    summary_completion_tokens += summary_completion;
                    if let (Some(a), Some(b)) = (summary_cost, *sc) {
                        summary_cost = Some(a + b);
                    } else if summary_cost.is_none() {
                        summary_cost = *sc;
                    }
                }
            }
            Event::ToolStart { name, args, .. } => {
                calls.push((name.clone(), canonical(args)));
                tool_names.push(name.clone());
            }
            _ => {}
        }
    }
    for spend in by_map.values_mut() {
        spend.cached_share =
            if spend.prompt_tokens > 0 { spend.cached_tokens as f64 / spend.prompt_tokens as f64 } else { 0.0 };
    }
    let mut counts: HashMap<(String, String), usize> = HashMap::new();
    for k in &calls {
        *counts.entry(k.clone()).or_default() += 1;
    }
    let mut repeated_calls: Vec<RepeatedCall> = counts
        .into_iter()
        .filter(|(_, c)| *c >= 2)
        .map(|((tool, args), count)| RepeatedCall { tool, args: crate::text::truncate(&args, 120), count })
        .collect();
    repeated_calls.sort_by(|a, b| (Reverse(a.count), &a.tool, &a.args).cmp(&(Reverse(b.count), &b.tool, &b.args)));
    repeated_calls.truncate(10);

    let mut sequences = Vec::new();
    for len in [2usize, 3usize] {
        if tool_names.len() < len {
            continue;
        }
        let mut candidates: Vec<Vec<String>> = Vec::new();
        for w in tool_names.windows(len) {
            if !candidates.iter().any(|c| c.as_slice() == w) {
                candidates.push(w.to_vec());
            }
        }
        for cand in candidates {
            let mut count = 0usize;
            let mut i = 0usize;
            while i + len <= tool_names.len() {
                if tool_names[i..i + len] == *cand.as_slice() {
                    count += 1;
                    i += len;
                } else {
                    i += 1;
                }
            }
            if count >= 2 {
                sequences.push(RepeatedSequence { tools: cand, count });
            }
        }
    }
    sequences.sort_by(|a, b| {
        (Reverse(a.count), Reverse(a.tools.len()), &a.tools).cmp(&(Reverse(b.count), Reverse(b.tools.len()), &b.tools))
    });
    sequences.truncate(10);

    UsageReport {
        session_id,
        by_model: by_map.into_values().collect(),
        summary_calls,
        summary_prompt_tokens,
        summary_completion_tokens,
        summary_cost,
        cache: CacheStats {
            requests: cache_requests,
            prompt_tokens: cache_prompt,
            cached_tokens: cache_cached,
            overall_share: if cache_prompt > 0 { cache_cached as f64 / cache_prompt as f64 } else { 0.0 },
            drops,
        },
        repeated_calls,
        repeated_sequences: sequences,
        context: super::report_context::context(entries),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::payload::{Cut, ModelSwitch, Request, Summary};
    use crate::llm::{Effort, Message};
    use crate::manifest::Manifest;

    fn entry(seq: i64, event: Event) -> Entry {
        Entry { seq, at_ms: 0, event }
    }
    fn head(model: &str) -> Event {
        Event::Head {
            id: "s".into(),
            harness: "construct".into(),
            version: "0".into(),
            cwd: "/".into(),
            model: model.into(),
            manifest: Manifest::foreign(&crate::config::Config::default()),
            parent_session: None,
            parent_call_id: None,
            origin: None,
            fork_of: None,
            fork_seq: None,
        }
    }
    fn usage(prompt: u64, completion: u64, cached: u64, cost: Option<f64>, served: Option<&str>) -> Event {
        Event::Usage { prompt, completion, cached, cache_write: 0, cost, served: served.map(str::to_string) }
    }
    fn model(m: &str) -> Event {
        Event::Model(ModelSwitch {
            model: m.into(),
            provider: None,
            context_window: 1000,
            max_tokens: None,
            effort: Effort::default(),
        })
    }
    fn compacted(sp: u64, sc: u64, cost: Option<f64>, cut: Option<Cut>) -> Event {
        Event::Compacted {
            before: 0,
            after: 0,
            mode: "summarize".into(),
            reason: "threshold".into(),
            tokens_before: 0,
            tokens_after: 0,
            budget: 0,
            reached: false,
            ms: 0,
            summary_prompt: sp,
            summary_completion: sc,
            summary_cached: 0,
            summary_fork: false,
            summary_hit: false,
            summary_cost: cost,
            fallback: None,
            summary_refusal: None,
            cut,
        }
    }

    #[test]
    fn multi_model_and_summary_totals() {
        let entries = vec![
            entry(1, head("m1")),
            entry(2, usage(100, 10, 50, Some(0.1), Some("m1"))),
            entry(3, model("m2")),
            entry(4, usage(200, 20, 100, Some(0.2), Some("m2"))),
            entry(5, compacted(30, 5, Some(0.01), None)),
        ];
        let r = usage_report(Some("s".into()), &entries);
        assert_eq!(r.by_model.len(), 2);
        assert_eq!(r.by_model[0].model, "m1");
        assert_eq!(r.by_model[0].requests, 1);
        assert_eq!(r.by_model[0].cached_share, 0.5);
        assert_eq!(r.by_model[0].cost, Some(0.1));
        assert_eq!(r.by_model[1].model, "m2");
        assert_eq!(r.by_model[1].prompt_tokens, 200);
        assert_eq!((r.summary_calls, r.summary_prompt_tokens, r.summary_completion_tokens), (1, 30, 5));
        assert_eq!(r.summary_cost, Some(0.01));
    }

    #[test]
    fn cache_drop_only_on_large_drop_from_warm_cache() {
        let e = vec![
            entry(1, head("m")),
            entry(2, usage(100, 0, 0, None, None)),
            entry(3, usage(100, 0, 80, None, None)),
            entry(4, usage(100, 0, 10, None, None)),
        ];
        let r = usage_report(None, &e);
        assert_eq!(r.cache.drops.len(), 1);
        assert_eq!(r.cache.drops[0].call_index, 3);
        assert!((r.cache.drops[0].prev_share - 0.8).abs() < 1e-9);
        assert!((r.cache.drops[0].share - 0.1).abs() < 1e-9);
        let e2 =
            vec![entry(1, head("m")), entry(2, usage(100, 0, 80, None, None)), entry(3, usage(100, 0, 75, None, None))];
        assert!(usage_report(None, &e2).cache.drops.is_empty());
    }

    #[test]
    fn repeated_calls_normalize_key_order() {
        let e = vec![
            entry(1, head("m")),
            entry(
                2,
                Event::ToolStart { id: "1".into(), name: "read".into(), args: r#"{"path":"a.rs","offset":1}"#.into() },
            ),
            entry(
                3,
                Event::ToolStart { id: "2".into(), name: "read".into(), args: r#"{"offset":1,"path":"a.rs"}"#.into() },
            ),
            entry(4, Event::ToolStart { id: "3".into(), name: "read".into(), args: r#"{"path":"b.rs"}"#.into() }),
        ];
        let r = usage_report(None, &e);
        assert_eq!(r.repeated_calls.len(), 1);
        assert_eq!(r.repeated_calls[0].count, 2);
    }

    #[test]
    fn recurring_sequences_non_overlapping() {
        let names = ["read", "edit", "bash", "read", "edit", "bash"];
        let e: Vec<Entry> = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                entry(i as i64 + 1, Event::ToolStart { id: i.to_string(), name: n.to_string(), args: "{}".into() })
            })
            .collect();
        let r = usage_report(None, &e);
        let triple = r.repeated_sequences.iter().find(|s| s.tools.len() == 3).expect("triple");
        assert_eq!(triple.tools, vec!["read", "edit", "bash"]);
        assert_eq!(triple.count, 2);
        assert!(r.repeated_sequences.iter().any(|s| s.tools == vec!["read", "edit"] && s.count == 2));
        assert!(r.repeated_sequences.iter().any(|s| s.tools == vec!["edit", "bash"] && s.count == 2));
    }

    #[test]
    fn context_composition_with_compaction() {
        let cut = Cut { elide: vec![], summary: Some(Summary { upto: 2, text: "SUMMARY-TEXT".into(), request: None }) };
        let e = vec![
            entry(1, head("m")),
            entry(2, Event::System { message: Message::system("sys") }),
            entry(3, Event::User { message: Message::user("hi there") }),
            entry(4, Event::Assistant { message: Message::text("assistant", "hello") }),
            entry(5, Event::ToolResult { id: "1".into(), message: Message::tool("1", "tool output") }),
            entry(6, compacted(10, 5, None, Some(cut))),
            entry(
                7,
                Event::Request(Request {
                    model: "m".into(),
                    bytes: 12000,
                    n_tools: 13,
                    tools: vec![],
                    max_tokens: None,
                }),
            ),
        ];
        let r = usage_report(None, &e);
        assert!(
            r.context.system_bytes > 0
                && r.context.history_bytes > 0
                && r.context.tool_result_bytes > 0
                && r.context.summary_bytes > 0,
            "{:?}",
            r.context
        );
        assert_eq!(r.context.last_request_bytes, Some(12000));
        assert_eq!(r.context.n_tools, Some(13));
        assert_eq!(
            r.context.tools_estimated_bytes,
            Some(
                12000
                    - (r.context.system_bytes
                        + r.context.summary_bytes
                        + r.context.history_bytes
                        + r.context.tool_result_bytes) as u64
            )
        );
        let rendered = r.render();
        for h in [
            "## Spend by model",
            "## Cache",
            "## Repeated tool calls",
            "## Recurring sequences",
            "## Context composition (last request)",
        ] {
            assert!(rendered.contains(h), "{h}\n{rendered}");
        }
    }
}
