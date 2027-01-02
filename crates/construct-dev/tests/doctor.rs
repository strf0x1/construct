//! `construct doctor` against servers with known faults (ADR 0109): each fault
//! is named, and a server without it is not accused.

use crate::common::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

/// What is wrong with a server. The default is a good one.
#[derive(Clone, Copy, Default)]
struct Faults {
    drops_reasoning: bool,
    /// As some Qwen templates do: only what follows the last user message.
    drops_reasoning_before_a_user: bool,
    drops_calls: bool,
    cut_reported_as_finished: bool,
    always_thinks: bool,
    only_the_template_stops_thinking: bool,
    no_cache: bool,
    no_usage: bool,
    /// Ends a call at the first tag inside its text, and closes the JSON.
    ends_at_a_tag: bool,
    leaks_parallel_calls: bool,
    /// Reads `anyOf [string, null]` as no type at all.
    retypes_nullable_text: bool,
}

/// The prompt as this server's template renders it, one string a message.
fn render(f: Faults, req: &Value) -> Vec<String> {
    let messages = req["messages"].as_array().unwrap();
    let last_user = messages.iter().rposition(|m| m["role"] == "user").unwrap_or(0);
    messages
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let mut s = format!("{}:{}", m["role"], m["content"].as_str().unwrap_or(""));
            if !f.drops_calls && m["tool_calls"].is_array() {
                s += &m["tool_calls"].to_string();
            }
            if !f.drops_reasoning && !(f.drops_reasoning_before_a_user && i < last_user) {
                s += m["reasoning_content"].as_str().unwrap_or("");
            }
            s
        })
        .collect()
}

/// The calls a good model makes when asked to copy text into a tool.
fn copy_calls(f: Faults, req: &Value) -> Option<Vec<(&'static str, Value)>> {
    let asked = req["messages"][0]["content"].as_str()?;
    match req["tools"][0]["function"]["name"].as_str()? {
        "find" => Some(["cats", "dogs", "birds"].iter().map(|t| ("find", json!({ "topic": t }))).collect()),
        "write_file" => {
            let text = asked.split_once("BEGIN\n")?.1.strip_suffix("END")?;
            let text = if f.ends_at_a_tag { text.split("</").next()? } else { text };
            Some(vec![("write_file", json!({ "path": "a.txt", "content": text }))])
        }
        "store" => {
            let label = if f.retypes_nullable_text { json!(42) } else { json!("42") };
            Some(vec![("store", json!({ "code": "42", "label": label, "count": 42 }))])
        }
        _ => None,
    }
}

fn answer(f: Faults, req: &Value, seen: &mut Vec<Vec<String>>) -> String {
    let tokens = |s: &[String]| s.iter().map(|s| s.len() / 4).sum::<usize>();
    let prompt = render(f, req);
    let same = |old: &Vec<String>| old.iter().zip(&prompt).take_while(|(a, b)| a == b).count();
    let cached = seen.iter().map(same).max().filter(|_| !f.no_cache).map_or(0, |n| tokens(&prompt[..n]));
    let max = req["max_tokens"].as_u64().unwrap();
    let mut deltas = vec![];
    let (finish, wrote) = if req["tools"][0]["function"]["name"] == "save_note" {
        // Cut at the limit, the arguments closed by the server.
        let call =
            json!({ "index": 0, "id": "c", "function": { "name": "save_note", "arguments": "{\"text\":\"1\\n2\"}" } });
        deltas.push(json!({ "tool_calls": [call] }));
        (if f.cut_reported_as_finished { "tool_calls" } else { "length" }, max)
    } else if let Some(calls) = copy_calls(f, req) {
        let call = |(i, (name, args)): (usize, &(&str, Value))| json!({ "index": i, "id": format!("c{i}"), "function": { "name": name, "arguments": args.to_string() } });
        if f.leaks_parallel_calls && calls.len() > 1 {
            deltas.push(json!({ "content": "<tool_call>find" }));
        } else {
            deltas.push(json!({ "tool_calls": calls.iter().enumerate().map(call).collect::<Vec<_>>() }));
        }
        ("tool_calls", 5)
    } else {
        let effort_off = req["reasoning_effort"] == "none" && !f.only_the_template_stops_thinking;
        let off = effort_off || req["chat_template_kwargs"]["enable_thinking"] == false;
        if f.always_thinks || !off {
            deltas.push(json!({ "reasoning_content": "17 * 23 is 391" }));
        }
        deltas.push(json!({ "content": "391" }));
        ("stop", 5)
    };
    seen.push(prompt.clone());
    let mut out: String =
        deltas.iter().map(|d| format!("data: {}\n\n", json!({ "choices": [{ "index": 0, "delta": d }] }))).collect();
    let mut end = json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": finish }] });
    if !f.no_usage {
        end["usage"] = json!({ "prompt_tokens": tokens(&prompt), "completion_tokens": wrote,
            "prompt_tokens_details": { "cached_tokens": cached } });
    }
    out.push_str(&format!("data: {end}\n\ndata: [DONE]\n\n"));
    out
}

/// Run the doctor on a server with `faults`; returns its report and its text.
fn examine(name: &str, faults: Faults, entry: &str) -> (Value, String) {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let port = rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(vec![]));
        let app = axum::Router::new().route(
            "/v1/chat/completions",
            axum::routing::post(move |axum::Json(req): axum::Json<Value>| {
                let reply = answer(faults, &req, &mut seen.lock().unwrap());
                async move { ([("content-type", "text/event-stream")], reply) }
            }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        port
    });
    let env = Env::new(name, json!({ "steps": [] }));
    env.config(&format!(
        "model = \"local/m\"\n[providers.local]\nbase_url = \"http://127.0.0.1:{port}/v1\"\n[providers.local.models.m]\n{entry}\n"
    ));
    let before = std::fs::read_to_string(env.home.join("config.toml")).unwrap();
    let out = env.run(&["doctor", "--json"]);
    let report: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{name}: {e}: {}", text(&out)));
    let failed = complaints(&report).iter().any(|(_, status)| status == "fail");
    assert_eq!(out.status.success(), !failed, "{name}: only a FAIL fails the run: {}", text(&out));
    let said = text(&env.run(&["doctor"]));
    assert_eq!(std::fs::read_to_string(env.home.join("config.toml")).unwrap(), before, "{name}: it wrote settings");
    (report, said)
}

/// `(probe, status)` of every finding that is not `ok`.
fn complaints(report: &Value) -> Vec<(String, String)> {
    let s = |v: &Value| v.as_str().unwrap().to_string();
    let findings = report["findings"].as_array().unwrap();
    findings.iter().filter(|f| f["status"] != "ok").map(|f| (s(&f["probe"]), s(&f["status"]))).collect()
}

#[test]
fn a_good_server_gets_no_complaint() {
    let (report, said) = examine("doctor-good", Faults::default(), "");
    assert_eq!(complaints(&report), [], "{report:#}");
    let probes: Vec<&Value> = report["findings"].as_array().unwrap().iter().map(|f| &f["probe"]).collect();
    assert_eq!(
        probes,
        ["reply", "thinking", "history", "reasoning", "parallel", "arguments", "types", "cut-off", "cache"]
    );
    assert!(!said.contains("suggested"), "{said}");
}

#[test]
fn each_fault_is_named_and_nothing_else_is() {
    let good = Faults::default();
    // `reasoning = "drop"` in the entry must not be mistaken for the server's.
    for (name, faults, probe, status) in [
        ("doctor-drops", Faults { drops_reasoning: true, ..good }, "reasoning", "warn"),
        ("doctor-nudge", Faults { drops_reasoning_before_a_user: true, ..good }, "reasoning", "warn"),
        ("doctor-thinks", Faults { always_thinks: true, ..good }, "thinking", "warn"),
        ("doctor-cache", Faults { no_cache: true, ..good }, "cache", "unknown"),
        ("doctor-tag", Faults { ends_at_a_tag: true, ..good }, "arguments", "warn"),
        ("doctor-leak", Faults { leaks_parallel_calls: true, ..good }, "parallel", "fail"),
        ("doctor-types", Faults { retypes_nullable_text: true, ..good }, "types", "warn"),
    ] {
        let (report, _) = examine(name, faults, "reasoning = \"drop\"");
        assert_eq!(complaints(&report), [(probe.into(), status.into())], "{name}: {report:#}");
    }
    let (report, _) = examine("doctor-no-usage", Faults { no_usage: true, ..good }, "");
    let unknown = complaints(&report);
    assert!(unknown.iter().all(|(_, status)| status == "unknown") && unknown.len() == 3, "{report:#}");
}

#[test]
fn dropped_tool_calls_fail_the_run() {
    let faults = Faults { drops_calls: true, ..Faults::default() };
    let (report, said) = examine("doctor-history", faults, "");
    assert_eq!(complaints(&report), [("history".into(), "fail".into())], "{report:#}");
    assert!(said.contains("m: 1 of 9 checks failed"), "{said}");
}

#[test]
fn a_suggestion_names_the_models_entry_and_goes_away_once_set() {
    let faults = Faults { cut_reported_as_finished: true, only_the_template_stops_thinking: true, ..Faults::default() };
    let (report, said) = examine("doctor-suggest", faults, "");
    assert_eq!(complaints(&report), [("thinking".into(), "warn".into()), ("cut-off".into(), "warn".into())]);
    let want = "[providers.local.models.\"m\"]\n  template_thinking = true\n  max_tokens = 16384\n";
    assert!(said.contains(want), "{said}");
    let (report, _) = examine("doctor-suggested", faults, "template_thinking = true\nmax_tokens = 16384");
    assert_eq!(complaints(&report), [], "{report:#}");
}
