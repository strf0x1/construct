//! Compaction end to end: a scripted model with a small context window, and
//! what the model is sent as history grows. Every request must fit the
//! window, keep each tool result after the call that asked for it, and keep
//! the user's request; resume must see the compacted view, not the original.

use crate::common::*;
use serde_json::{Value, json};

/// `n` rounds that each read a distinct ~8 KB file, then an answer.
fn reads(n: usize) -> Value {
    let mut steps: Vec<Value> =
        (0..n).map(|i| json!({ "call": "read", "args": { "path": format!("big{i}.txt") } })).collect();
    steps.push(json!({ "text": "done reading" }));
    json!({ "steps": steps })
}

fn big_files(env: &Env) {
    for i in 0..12 {
        let body: String = (0..200).map(|l| format!("file {i} line {l:03}: some ordinary content here\n")).collect();
        std::fs::write(env.work.join(format!("big{i}.txt")), body).unwrap();
    }
}

/// Requests from the agent loop (the summarizer's carry no tools).
fn agent_requests(env: &Env) -> Vec<Value> {
    env.requests().into_iter().filter(|r| r["tools"].as_array().is_some_and(|t| !t.is_empty())).collect()
}

fn paired(req: &Value) -> bool {
    let mut open: Vec<String> = vec![];
    for m in req["messages"].as_array().unwrap() {
        match m["role"].as_str().unwrap() {
            "assistant" => {
                open = m["tool_calls"]
                    .as_array()
                    .map(|a| a.iter().map(|c| c["id"].as_str().unwrap().to_string()).collect())
                    .unwrap_or_default()
            }
            "tool" => {
                let id = m["tool_call_id"].as_str().unwrap();
                let Some(i) = open.iter().position(|x| x == id) else { return false };
                open.remove(i);
            }
            _ => {}
        }
    }
    true
}

fn log(env: &Env) -> Vec<Value> {
    std::fs::read_to_string(env.dir.join("log.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn compactions(env: &Env) -> Vec<Value> {
    env.journal().into_iter().filter(|r| r.ty == "compacted").map(|r| r.payload).collect()
}

#[test]
fn a_long_single_turn_is_cut_by_eliding_and_resume_sees_the_cut() {
    let env = Env::with_window("compact-elide", reads(12), Some(16_384));
    // Keep the former everyday surface so this small-window scenario retains
    // its original prompt budget (ADR 0104).
    env.config("context_window = 16384\n[tools]\ninitial = [\"web\", \"memory\", \"history\", \"jobs\"]\n");
    big_files(&env);
    let out = env.run(&["run", "--no-learn", "read the big files"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("done reading"));

    assert!(log(&env).iter().all(|r| r["window_rejected"].is_null()), "no request overflowed");
    let cuts = compactions(&env);
    assert!(!cuts.is_empty(), "a single long turn compacts");
    assert!(
        cuts.iter().all(|c| c["mode"] == "elide" && c["reason"] == "threshold" && c["reached"] == true),
        "{cuts:?}"
    );
    let reqs = agent_requests(&env);
    assert!(reqs.iter().all(paired), "calls stay paired with results");
    let last = reqs.last().unwrap().to_string();
    assert!(last.contains("[elided to save context:"));
    // Each stub carries its own call's id, the one the history tool takes.
    let messages = reqs.last().unwrap()["messages"].as_array().unwrap();
    let stubs: Vec<(&str, &str)> = messages
        .iter()
        .filter_map(|m| Some((m["tool_call_id"].as_str()?, m["content"].as_str()?)))
        .filter(|(_, c)| c.starts_with("[elided to save context:"))
        .collect();
    assert!(!stubs.is_empty());
    assert!(stubs.iter().all(|(id, c)| c.contains(&format!("Recall it by id {id:?}"))), "{stubs:?}");
    assert!(last.contains("read the big files"), "the request is never cut");

    // Resume replays the cut: the next session starts from the compacted view.
    let before = reqs.last().unwrap()["messages"].as_array().unwrap().len();
    let out = env.run(&["run", "--no-learn", "-c", "and then?"]);
    assert!(out.status.success(), "{}", text(&out));
    let resumed = agent_requests(&env).last().unwrap().clone();
    assert!(resumed.to_string().contains("[elided to save context:"), "resume sees stubs, not the originals");
    assert!(resumed["messages"].as_array().unwrap().len() >= before);
    assert!(log(&env).iter().all(|r| r["window_rejected"].is_null()));
}

#[test]
fn a_4k_window_is_planned_as_4k_and_reads_page_to_fit_it() {
    // #95: the window was floored at 8192, so a 4k model overflowed once
    // before construct learned its size; and one ~10 KB read was most of it.
    let env = Env::with_window("compact-4k", reads(6), Some(4096));
    // Keep the former everyday surface so this small-window scenario retains
    // its original prompt budget (ADR 0104).
    env.config("context_window = 4096\n[tools]\ninitial = [\"web\", \"memory\", \"history\", \"jobs\"]\n");
    big_files(&env);
    let out = env.run(&["run", "--no-learn", "read the big files"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("done reading"));
    assert!(log(&env).iter().all(|r| r["window_rejected"].is_null()), "no request overflowed, the first included");

    let reads: Vec<Value> = env.journal().into_iter().filter(|r| r.ty == "tool_end").map(|r| r.payload).collect();
    assert!(!reads.is_empty());
    for r in &reads {
        let out = r["output"].as_str().unwrap();
        assert!(out.len() < 4096, "a result fits a quarter of the budget: {} bytes", out.len());
        assert!(out.contains("Use offset to read more"), "a read cut short says how to go on: {out}");
    }
    let cuts = compactions(&env);
    assert!(!cuts.is_empty(), "the journal shows the cuts");
    assert!(cuts.iter().all(|c| c["budget"] == 3584), "planned against 4096 less its reserve: {cuts:?}");
}

#[test]
fn a_round_of_parallel_reads_shares_one_cap_and_fits_an_8k_window() {
    // #95 pilot: models read a whole package in one round, and the newest
    // round is never cut, so ten reads at one result's cap overflowed 8k.
    let reads: Vec<Value> =
        (0..10).map(|i| json!({ "call": "read", "args": { "path": format!("big{}.txt", i % 3) } })).collect();
    let env = Env::with_window(
        "compact-round",
        json!({ "steps": [{ "calls": reads }, { "text": "done reading" }] }),
        Some(8192),
    );
    env.config("context_window = 8192\n");
    big_files(&env);
    let out = env.run(&["run", "--no-learn", "read the big files"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("done reading"));
    assert!(log(&env).iter().all(|r| r["window_rejected"].is_null()), "the round fit the window");
    let outs: Vec<usize> = env
        .journal()
        .into_iter()
        .filter(|r| r.ty == "tool_end")
        .map(|r| r.payload["output"].as_str().unwrap().len())
        .collect();
    assert_eq!(outs.len(), 10);
    // Half of a 7168-token budget, at four bytes a token, split ten ways.
    assert!(outs.iter().all(|&n| n <= 1434), "each read paged to its share: {outs:?}");
}

#[test]
fn overflow_is_recovered_by_a_forced_cut_and_one_resend() {
    // construct believes the window is 128k; the model's is 12k.
    let env = Env::with_window("compact-overflow", reads(10), Some(12_000));
    big_files(&env);
    let out = env.run(&["run", "--no-learn", "read the big files"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("done reading"), "{}", text(&out));
    let rejected: Vec<usize> =
        log(&env).iter().enumerate().filter(|(_, r)| r["window_rejected"] == true).map(|(i, _)| i).collect();
    assert_eq!(rejected.len(), 1, "after one rejection construct plans against the window the provider stated");
    let l = log(&env);
    for i in rejected {
        assert!(l.get(i + 1).is_some_and(|r| r["window_rejected"].is_null()), "every rejection's resend fits");
    }
    let cuts = compactions(&env);
    assert!(cuts.iter().any(|c| c["reason"] == "overflow"), "{cuts:?}");
    assert!(agent_requests(&env).iter().all(paired));
}

#[test]
fn rounds_too_big_to_elide_are_summarized_with_the_request_pinned() {
    // The calls themselves (write contents) fill the window; results are tiny.
    let mut steps: Vec<Value> = (0..10)
        .map(|i| json!({ "call": "write", "args": { "path": format!("out{i}.txt"), "content": "w".repeat(6000) } }))
        .collect();
    steps.push(json!({ "text": "all written" }));
    let env = Env::with_window(
        "compact-summary",
        json!({ "steps": steps, "side": ["## Goal\nSUMMARY-1", "## Goal\nSUMMARY-2", "## Goal\nSUMMARY-3"] }),
        Some(16_384),
    );
    // A catalog price, so the summaries are priced as the loop's requests are.
    env.config(
        "context_window = 16384\nmodel = \"test/priced\"\n[compaction]\nfork = false\n[models.\"test/priced\"]\npricing = { prompt = 1.0, completion = 2.0 }\n",
    );
    let out = env.run(&["run", "--no-learn", "write ten files of w"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("all written"));
    assert!((0..10).all(|i| env.work.join(format!("out{i}.txt")).exists()));

    let cuts = compactions(&env);
    let s = cuts.iter().find(|c| c["mode"] == "summarize").unwrap_or_else(|| panic!("a summary cut: {cuts:?}"));
    assert!(s["summary_prompt"].as_u64().unwrap() > 0, "the summarizer's usage is journaled");
    assert!(s["summary_cost"].as_f64().unwrap() > 0.0, "and priced");
    // The session's totals (the status line, `/status`) bill the summaries too.
    let db = construct_core::journal::Journal::open(&env.journal_path(&env.work)).unwrap();
    let id = env.sessions().remove(0);
    let totals = construct_core::journal::Totals::of(&db.since(&id, 0).unwrap());
    let summarized: Vec<&Value> = cuts.iter().filter(|c| c["mode"] == "summarize").collect();
    let usage_rows = env.journal().into_iter().filter(|r| r.ty == "usage").count() as u64;
    assert_eq!(totals.requests, usage_rows + summarized.len() as u64);
    assert!(cuts.iter().all(|c| c["summary_refusal"].is_null()), "a kept summary records no refusal");
    let summary_prompt: u64 = summarized.iter().map(|c| c["summary_prompt"].as_u64().unwrap()).sum();
    assert_eq!(totals.side_calls().map(|s| s.prompt_tokens).unwrap_or_default(), summary_prompt);
    // The summarizer was asked with its own prompt and the replaced rounds;
    // a second summary is asked to build on the first.
    let side: Vec<Value> =
        env.requests().into_iter().filter(|r| r["tools"].as_array().is_none_or(|t| t.is_empty())).collect();
    assert!(side[0]["messages"][0]["content"].as_str().unwrap().starts_with("You compact an agent's working context"));
    assert!(side.len() >= 2, "ten big rounds in a 16k window take more than one summary");
    let second = side[1]["messages"][1]["content"].as_str().unwrap();
    assert!(second.starts_with("EARLIER SUMMARY:\n## Goal\nSUMMARY-1"), "{second}");
    let reqs = agent_requests(&env);
    assert!(reqs.iter().all(paired));
    let last = &reqs.last().unwrap()["messages"];
    let head = last[1]["content"].as_str().unwrap();
    assert!(head.contains(&format!("SUMMARY-{}", side.len())), "{head}");
    assert!(head.ends_with("write ten files of w"), "the request is pinned verbatim under the summary");
    assert!(log(&env).iter().all(|r| r["window_rejected"].is_null()));
}

/// Ten rounds of big writes in a 16k window, so a summary is asked for;
/// `side` answers the summarizer.
fn summarized(name: &str, config: &str, side: Value) -> Env {
    let mut steps: Vec<Value> = (0..10)
        .map(|i| json!({ "call": "write", "args": { "path": format!("out{i}.txt"), "content": "w".repeat(6000) } }))
        .collect();
    steps.push(json!({ "text": "all written" }));
    let env = Env::with_window(name, json!({ "steps": steps, "side": side }), Some(16_384));
    // Forking is on by default (ADR 0089); tests asserting on the plain
    // summarizer opt out explicitly unless `config` sets `fork` itself.
    let config =
        if config.contains("fork") { config.to_string() } else { format!("[compaction]\nfork = false\n{config}") };
    env.config(&format!("context_window = 16384\n{config}"));
    let out = env.run(&["run", "--no-learn", "write ten files of w"]);
    assert!(out.status.success(), "{}", text(&out));
    env
}

fn side_requests(env: &Env) -> Vec<Value> {
    env.requests().into_iter().filter(|r| r["tools"].as_array().is_none_or(|t| t.is_empty())).collect()
}

/// A compaction fork carries the live tools and appends the summarize instruction.
fn is_fork(req: &Value) -> bool {
    req["messages"]
        .as_array()
        .and_then(|m| m.last())
        .and_then(|m| m["content"].as_str())
        .is_some_and(|c| c.starts_with("Summarize the conversation above"))
}

#[test]
fn a_compaction_fork_reuses_the_full_live_prefix_and_plain_does_not() {
    let plain = summarized("fork-off", "[compaction]\nfork = false\n", json!(vec!["## Goal\nSUMMARY-PLAIN"; 4]));
    let plain_cuts = compactions(&plain);
    let plain_summary = plain_cuts
        .iter()
        .find(|c| c["mode"] == "summarize")
        .unwrap_or_else(|| panic!("a plain summary cut: {plain_cuts:?}"));
    assert!(plain_summary["summary_prompt"].as_u64().unwrap() > 0);
    assert_eq!(plain_summary["summary_cached"], 0, "{plain_summary:?}");
    assert!(plain_summary["summary_fork"].as_bool().is_none_or(|b| !b), "{plain_summary:?}");

    // Default config (`fork = true`) forks automatically.
    let fork = summarized("fork-default", "[compaction]\nfork = true\n", json!(vec!["## Goal\nSUMMARY-FORK"; 4]));
    let fork_default = {
        let mut steps: Vec<Value> = (0..10)
            .map(|i| json!({ "call": "write", "args": { "path": format!("out{i}.txt"), "content": "w".repeat(6000) } }))
            .collect();
        steps.push(json!({ "text": "all written" }));
        let env = Env::with_window(
            "fork-implicit-default",
            json!({ "steps": steps, "side": vec!["## Goal\nSUMMARY-FORK"; 4] }),
            Some(16_384),
        );
        env.config("context_window = 16384\n");
        let out = env.run(&["run", "--no-learn", "write ten files of w"]);
        assert!(out.status.success(), "{}", text(&out));
        env
    };
    assert!(fork_default.requests().iter().any(is_fork), "fork is on by default");
    let fork_cuts = compactions(&fork);
    let fork_summary = fork_cuts
        .iter()
        .find(|c| c["mode"] == "summarize")
        .unwrap_or_else(|| panic!("a forked summary cut: {fork_cuts:?}"));
    assert!(fork_summary["summary_prompt"].as_u64().unwrap() > 0);
    assert!(fork_summary["summary_cached"].as_u64().unwrap() > 0, "fork reused cached prefix: {fork_summary:?}");
    assert_eq!(fork_summary["summary_fork"], true, "{fork_summary:?}");
    assert_eq!(fork_summary["summary_hit"], true, "{fork_summary:?}");

    let forked: Vec<Value> = fork.requests().into_iter().filter(is_fork).collect();
    assert_eq!(forked.len(), fork_cuts.iter().filter(|c| c["mode"] == "summarize").count());
    assert!(forked[0]["tools"].as_array().is_some_and(|t| !t.is_empty()));
    assert!(!plain.requests().iter().any(is_fork));

    let head = agent_requests(&fork).last().unwrap()["messages"][1]["content"].as_str().unwrap().to_string();
    assert!(head.contains("SUMMARY-FORK"), "{head}");
}

#[test]
fn summaries_ask_for_no_reasoning_and_the_main_loop_for_the_providers_effort() {
    // #455: a thinking model spent whole summary limits reasoning (#452).
    let env = summarized(
        "effort-standard",
        "[provider]\nreasoning_effort = \"high\"\n",
        json!(vec!["## Goal\nSUMMARY-1"; 3]),
    );
    let side = side_requests(&env);
    assert!(!side.is_empty());
    assert!(
        side.iter().all(|r| r["reasoning_effort"] == "none" && r.get("chat_template_kwargs").is_none()),
        "{side:?}"
    );
    assert!(agent_requests(&env).iter().all(|r| r["reasoning_effort"] == "high"));
}

#[test]
fn a_template_switch_turns_summary_thinking_off_and_leaves_the_main_loop_alone() {
    let env =
        summarized("effort-template", "[provider]\ntemplate_thinking = true\n", json!(vec!["## Goal\nSUMMARY-1"; 3]));
    let side = side_requests(&env);
    assert!(!side.is_empty());
    for r in &side {
        assert_eq!(r["chat_template_kwargs"], json!({ "enable_thinking": false }), "{r}");
        assert!(r.get("reasoning_effort").is_none(), "some servers reject \"none\": {r}");
    }
    let main = agent_requests(&env);
    assert!(main.iter().all(|r| r.get("reasoning_effort").is_none() && r.get("chat_template_kwargs").is_none()));
}

#[test]
fn a_provider_that_rejects_the_effort_gets_the_summary_again_without_it() {
    let rejected = json!({ "status": 400, "body": r#"{"error":{"message":"Unrecognized request argument supplied: reasoning_effort","type":"invalid_request_error"}}"# });
    let env = summarized(
        "effort-rejected",
        "",
        json!([rejected, "## Goal\nSUMMARY-1", "## Goal\nSUMMARY-2", "## Goal\nSUMMARY-3"]),
    );
    let side = side_requests(&env);
    assert_eq!(side[0]["reasoning_effort"], "none");
    assert!(side[1].get("reasoning_effort").is_none(), "the retry drops the field: {}", side[1]);
    assert!(compactions(&env).iter().any(|c| c["mode"] == "summarize"), "the retried summary was kept");
    let notes: Vec<Value> = env.journal().into_iter().filter(|r| r.ty == "note").map(|r| r.payload).collect();
    assert!(
        notes
            .iter()
            .any(|n| n["kind"] == "param_rejected" && n["detail"].as_str().unwrap().contains("reasoning_effort")),
        "{notes:?}"
    );
}

/// Rounds of `writes_with_cut_off_summaries` that pass the threshold of a 16k
/// window but still fit it.
const N_FIT: usize = 6;

/// `n` rounds whose calls (write contents) are big and whose results are too
/// small to stub, then an answer; every summary hits the output limit after a
/// long (non-looping) reasoning stream.
fn writes_with_cut_off_summaries(n: usize) -> Value {
    let mut steps: Vec<Value> = (0..n)
        .map(|i| json!({ "call": "write", "args": { "path": format!("out{i}.txt"), "content": "w".repeat(6000) } }))
        .collect();
    steps.push(json!({ "text": "all written" }));
    let mut reasoning: String = (0..120).map(|i| format!("analyzing round {i} details carefully; ")).collect();
    reasoning.push_str("END-OF-THINKING");
    let side: Vec<Value> =
        (0..10).map(|_| json!({ "text": "## Goal\nhalf a summ", "reasoning": reasoning, "length": true })).collect();
    json!({ "steps": steps, "side": side })
}

#[test]
fn a_summary_cut_off_falls_back_to_a_digest_reaches_target_and_replays_on_resume() {
    let env = Env::with_window("compact-summary-limit", writes_with_cut_off_summaries(N_FIT), Some(16_384));
    env.config("context_window = 16384\n");
    let out = env.run(&["run", "--no-learn", "write the files of w"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("all written"));
    assert!(log(&env).iter().all(|r| r["window_rejected"].is_null()), "no request overflowed");

    let rows = env.journal();
    assert!(rows.iter().all(|r| r.ty != "error"), "{:?}", rows.iter().map(|r| &r.ty).collect::<Vec<_>>());
    let cuts = compactions(&env);
    let digest =
        cuts.iter().find(|c| c["mode"] == "digest").unwrap_or_else(|| panic!("expected a digest cut: {cuts:?}"));
    assert_eq!(digest["reached"], true, "deterministic cut must reach target: {digest:?}");
    assert!(digest["fallback"].as_str().is_some_and(|f| f.contains("hit the output limit")), "{digest:?}");
    let tail = digest["summary_refusal"]["reasoning_tail"]
        .as_str()
        .unwrap_or_else(|| panic!("expected reasoning tail: {digest:?}"));
    assert!(tail.len() <= 2000, "tail length {}", tail.len());
    assert!(tail.ends_with("END-OF-THINKING"), "{tail}");

    let reqs = agent_requests(&env);
    assert!(reqs.iter().all(paired));
    let last_head = reqs.last().unwrap()["messages"][1]["content"].as_str().unwrap();
    assert!(last_head.contains("Mechanical digest"), "{last_head}");
    assert!(last_head.contains("out0.txt"), "edited files preserved in digest: {last_head}");
    assert!(last_head.ends_with("write the files of w"), "pinned request kept verbatim: {last_head}");

    // Resume replays the deterministic digest cut identically.
    let out = env.run(&["run", "--no-learn", "-c", "and then?"]);
    assert!(out.status.success(), "{}", text(&out));
    let resumed_head = agent_requests(&env).last().unwrap()["messages"][1]["content"].as_str().unwrap().to_string();
    assert!(resumed_head.contains("Mechanical digest"), "{resumed_head}");
}

#[test]
fn a_refused_summary_journals_the_reasoning_that_spent_its_limit() {
    // #454: a thinking model can spend the whole summary limit reasoning and
    // write no text at all; the journal keeps what it was thinking.
    // Each round writes a big file and reads it back: stubbing the reads
    // can't reach the target past the big writes, so a summary is planned,
    // refused, and the cut falls back to eliding (the `compacted` path).
    let thought = format!("é{}", (0..200).map(|i| format!("check cut step {i:03}. ")).collect::<String>());
    let mut steps: Vec<Value> = (0..N_FIT)
        .flat_map(|i| {
            let path = format!("out{i}.txt");
            [
                json!({ "call": "write", "args": { "path": path, "content": "w".repeat(4000) } }),
                json!({ "call": "read", "args": { "path": path } }),
            ]
        })
        .collect();
    steps.push(json!({ "text": "all written" }));
    let side: Vec<Value> = (0..10).map(|_| json!({ "text": "", "reasoning": thought, "length": true })).collect();
    let script = json!({ "steps": steps, "side": side });
    let env = Env::with_window("compact-summary-reasoning", script, Some(16_384));
    env.config("context_window = 16384\n");
    let out = env.run(&["run", "--no-learn", "write the files of w"]);
    assert!(out.status.success(), "{}", text(&out));

    let cuts: Vec<Value> = env.journal().into_iter().filter(|r| r.ty == "compacted").map(|r| r.payload).collect();
    let (refused, kept): (Vec<&Value>, Vec<&Value>) = cuts.iter().partition(|c| c["fallback"].is_string());
    assert!(!refused.is_empty(), "{cuts:?}");
    for c in refused {
        assert!(c["fallback"].as_str().unwrap().contains("after 0 chars"), "{c}");
        let r = &c["summary_refusal"];
        assert_eq!(r["reasoning_chars"].as_u64(), Some(thought.chars().count() as u64), "{c}");
        let tail = r["reasoning_tail"].as_str().unwrap();
        assert!(tail.len() <= 2000 && tail.len() > 1900 && thought.ends_with(tail), "the last 2000 bytes: {tail:?}");
    }
    assert!(kept.iter().all(|c| c["summary_refusal"].is_null()), "only a refusal records one");
}

#[test]
fn a_summary_cut_off_on_overflow_recovers_with_a_mechanical_digest() {
    // construct believes the window is 128k; the model's is 12k, and every
    // summary hits the output limit. Deterministic fallback cuts older rounds
    // anyway so the overflow recovers and the run completes.
    let env = Env::with_window("compact-summary-limit-overflow", writes_with_cut_off_summaries(10), Some(12_000));
    let out = env.run(&["run", "--no-learn", "write the files of w"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("all written"));
    assert!((0..10).all(|i| env.work.join(format!("out{i}.txt")).exists()));
    let cuts = compactions(&env);
    assert!(cuts.iter().any(|c| c["mode"] == "digest" && c["reason"] == "overflow"), "{cuts:?}");
    assert!(agent_requests(&env).iter().all(paired));
}

#[test]
fn an_overflow_with_no_droppable_rounds_fails_the_run() {
    let env = Env::with_window("compact-uncuttable-overflow", json!({ "steps": [] }), Some(2000));
    let huge = "x".repeat(20_000);
    let out = env.run(&["run", "--no-learn", &huge]);
    assert!(!out.status.success(), "{}", text(&out));
    let errors: Vec<String> =
        env.journal().into_iter().filter(|r| r.ty == "error").map(|r| r.payload["message"].to_string()).collect();
    assert!(errors.iter().any(|e| e.contains("nothing is left to cut")), "{errors:?}");
}

#[test]
fn a_summary_reasoning_loop_aborts_early_and_falls_back_to_digest() {
    let mut steps: Vec<Value> = (0..N_FIT)
        .map(|i| json!({ "call": "write", "args": { "path": format!("out{i}.txt"), "content": "w".repeat(6000) } }))
        .collect();
    steps.push(json!({ "text": "all written" }));
    let looping = "Wait, check again. ".repeat(20);
    // `stall_ms: 60000` proves the detector aborts the summary stream immediately
    // on the cycle instead of waiting for the stream to end or time out.
    let side: Vec<Value> = (0..10).map(|_| json!({ "text": "", "reasoning": looping, "stall_ms": 60_000 })).collect();
    let env = Env::with_window("compact-summary-loop", json!({ "steps": steps, "side": side }), Some(16_384));
    env.config("context_window = 16384\n");
    let started = std::time::Instant::now();
    let out = env.run(&["run", "--no-learn", "write the files"]);
    assert!(started.elapsed() < std::time::Duration::from_secs(15), "summary stream did not abort early");
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("all written"));

    let cuts = compactions(&env);
    let digest = cuts.iter().find(|c| c["mode"] == "digest").unwrap_or_else(|| panic!("expected digest cut: {cuts:?}"));
    assert_eq!(digest["reached"], true, "{digest:?}");
    assert!(digest["fallback"].as_str().is_some_and(|f| f.contains("reasoning loop")), "{digest:?}");
    assert!(
        digest["summary_refusal"]["reasoning_tail"].as_str().is_some_and(|t| t.contains("Wait, check again.")),
        "{digest:?}"
    );
    assert!(env.journal().iter().all(|r| r.ty != "error"));
}

#[test]
fn a_resumed_turn_is_sized_with_the_ratio_its_last_request_measured() {
    // #218: dense content (2 bytes a token) at a 64k window. Every user turn
    // is a new process, and the ratio learned in the last one was thrown away,
    // so a turn's first request was sized at the 4.0 default: it passed the
    // 0.7 threshold and then the window. The journal's last request and the
    // usage that answered it restore the measured ratio.
    let env = Env::with_window_bytes("compact-resume-ratio", json!({ "steps": [] }), Some(65_536), 2.0);
    env.config("context_window = 65536\n");
    for turn in 0..8 {
        let report = format!("report {turn}: {}", "x".repeat(20_000));
        let out = env.run(&["run", "--no-learn", "-c", &report]);
        assert!(out.status.success(), "turn {turn}: {}", text(&out));
    }
    let rejected: Vec<Value> = log(&env).into_iter().filter(|r| r["window_rejected"] == true).collect();
    assert!(rejected.is_empty(), "no request passed the window: {rejected:?}");
    let cuts = compactions(&env);
    assert!(cuts.iter().any(|c| c["reason"] == "threshold"), "the threshold cut before the window: {cuts:?}");
}

#[test]
fn llama_cpp_overflow_recovers_and_learns_n_ctx() {
    // llama.cpp returns `"exceed_context_size_error"` with `"exceeds the
    // available context size (N tokens)"` and JSON `n_ctx` / `n_prompt_tokens`.
    let llama_400 = json!({
        "error": {
            "code": 400,
            "message": "request (9500 tokens) exceeds the available context size (8192 tokens), try increasing it",
            "type": "exceed_context_size_error",
            "n_prompt_tokens": 9500,
            "n_ctx": 8192
        }
    })
    .to_string();
    let env = Env::new(
        "compact-llamacpp-overflow",
        json!({ "steps": [
            { "call": "read", "args": { "path": "big0.txt" } },
            { "call": "read", "args": { "path": "big1.txt" } },
            { "call": "read", "args": { "path": "big2.txt" } },
            { "status": 400, "body": llama_400 },
            { "text": "recovered after llama.cpp overflow" }
        ] }),
    );
    big_files(&env);
    let out = env.run(&["run", "--no-learn", "read the files"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("recovered after llama.cpp overflow"), "{}", text(&out));
    let cuts = compactions(&env);
    let ov =
        cuts.iter().find(|c| c["reason"] == "overflow").unwrap_or_else(|| panic!("expected overflow cut: {cuts:?}"));
    // Learned n_ctx = 8192 -> budget = 8192 - 1024 reserve = 7168.
    assert_eq!(ov["budget"], 7168, "{ov:?}");
}
