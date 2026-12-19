//! Detection for learned script tools (#186): n-grams over successful model
//! tool calls in a project's journal, with arguments reduced to their JSON key
//! shape so varying paths/patterns still match.

use crate::config::Paths;
use crate::event::Event;
use crate::journal;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

const MIN_LEN: usize = 2;
const MAX_LEN: usize = 4;
const MIN_OCCURRENCES: usize = 3;
const MIN_SESSIONS: usize = 2;
const MAX_CANDIDATES: usize = 6;
const MAX_EXAMPLES: usize = 2;
const ARGS_SHOWN: usize = 240;

/// One call as the learner sees it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Call {
    pub name: String,
    pub args: String,
}

/// A repeated sequence of calls, with concrete argument samples.
#[derive(Debug, Clone, Serialize)]
pub struct Sequence {
    pub signature: String,
    pub occurrences: usize,
    pub sessions: usize,
    pub examples: Vec<Vec<Call>>,
}

/// Sorted keys of a JSON argument object, not values.
fn arg_shape(args: &str) -> String {
    match serde_json::from_str::<Value>(args) {
        Ok(Value::Object(map)) => {
            let mut keys: Vec<&str> = map.keys().map(String::as_str).collect();
            keys.sort_unstable();
            keys.join(",")
        }
        Ok(Value::Null) | Err(_) => String::new(),
        Ok(_) => "?".into(),
    }
}

fn token(call: &Call) -> String {
    let shape = arg_shape(&call.args);
    if shape.is_empty() { call.name.clone() } else { format!("{}({shape})", call.name) }
}

fn skipped(name: &str, learned: &BTreeSet<String>) -> bool {
    name == crate::tools::ENABLE_TOOLS
        || name == crate::skills::VIEW_TOOL
        || name == crate::skills::MANAGE_TOOL
        || learned.contains(name)
}

/// The successful model tool calls of one session, in order.
fn session_calls(entries: &[journal::Entry], learned: &BTreeSet<String>) -> Vec<Call> {
    let mut ok = HashMap::new();
    for e in entries {
        if let Event::ToolEnd { id, ok: succeeded, .. } = &e.event {
            ok.insert(id.as_str(), *succeeded);
        }
    }
    let mut out = Vec::new();
    for e in entries {
        let Event::Assistant { message } = &e.event else { continue };
        for tc in &message.tool_calls {
            if ok.get(tc.id.as_str()).copied() != Some(true) || skipped(&tc.function.name, learned) {
                continue;
            }
            out.push(Call {
                name: tc.function.name.clone(),
                args: crate::text::truncate(&tc.function.arguments, ARGS_SHOWN * 2),
            });
        }
    }
    out
}

#[derive(Default)]
struct Agg {
    occurrences: usize,
    sessions: BTreeSet<usize>,
    examples: Vec<Vec<Call>>,
    len: usize,
}

fn rank(sessions: Vec<Vec<Call>>) -> Vec<Sequence> {
    let mut aggs: BTreeMap<String, Agg> = BTreeMap::new();
    for (s, calls) in sessions.iter().enumerate() {
        for len in MIN_LEN..=MAX_LEN {
            if calls.len() < len {
                continue;
            }
            for start in 0..=calls.len() - len {
                let window = &calls[start..start + len];
                let signature: Vec<String> = window.iter().map(token).collect();
                let signature = signature.join(" -> ");
                let a = aggs.entry(signature).or_insert_with(|| Agg { len, ..Agg::default() });
                a.occurrences += 1;
                a.sessions.insert(s);
                if a.examples.len() < MAX_EXAMPLES {
                    a.examples.push(
                        window
                            .iter()
                            .map(|c| Call { name: c.name.clone(), args: crate::text::truncate(&c.args, ARGS_SHOWN) })
                            .collect(),
                    );
                }
            }
        }
    }
    let mut out: Vec<(Agg, String)> = aggs
        .into_iter()
        .filter(|(_, a)| a.occurrences >= MIN_OCCURRENCES && a.sessions.len() >= MIN_SESSIONS)
        .map(|(sig, a)| (a, sig))
        .collect();
    out.sort_by(|(a, sa), (b, sb)| {
        b.sessions
            .len()
            .cmp(&a.sessions.len())
            .then(b.occurrences.cmp(&a.occurrences))
            .then(b.len.cmp(&a.len))
            .then(sa.cmp(sb))
    });
    out.into_iter()
        .take(MAX_CANDIDATES)
        .map(|(a, signature)| Sequence {
            signature,
            occurrences: a.occurrences,
            sessions: a.sessions.len(),
            examples: a.examples,
        })
        .collect()
}

/// Repeated sequences across the sessions in `cwd`'s project journal.
pub(crate) fn detect(paths: &Paths, cwd: &Path, learned_names: &[String]) -> Vec<Sequence> {
    let file = journal::path(paths, cwd);
    if !file.exists() {
        return Vec::new();
    }
    let Ok(db) = journal::Journal::read_only(&file) else { return Vec::new() };
    let learned: BTreeSet<String> = learned_names.iter().cloned().collect();
    let mut sessions = Vec::new();
    for id in db.sessions().unwrap_or_default() {
        let calls = db.since(&id, 0).map(|entries| session_calls(&entries, &learned)).unwrap_or_default();
        if !calls.is_empty() {
            sessions.push(calls);
        }
    }
    rank(sessions)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, args: &str) -> Call {
        Call { name: name.into(), args: args.into() }
    }

    #[test]
    fn a_sequence_repeated_across_three_sessions_is_found_with_context() {
        let one = vec![
            call("grep", r#"{"pattern":"x","path":"src"}"#),
            call("read", r#"{"path":"src/a.rs"}"#),
            call("edit", r#"{"path":"src/a.rs"}"#),
        ];
        let two = vec![call("grep", r#"{"path":"lib","pattern":"y"}"#), call("read", r#"{"path":"lib/b.rs"}"#)];
        let three = vec![call("grep", r#"{"path":"src","pattern":"z"}"#), call("read", r#"{"path":"src/c.rs"}"#)];
        let found = rank(vec![one.clone(), two, three]);
        let seq = found
            .iter()
            .find(|s| s.signature == "grep(path,pattern) -> read(path)")
            .unwrap_or_else(|| panic!("{found:?}"));
        assert_eq!((seq.occurrences, seq.sessions), (3, 3));
        assert!(seq.examples[0][0].args.contains("src"));
        assert!(
            rank(vec![one, vec![call("read", r#"{"path":"only"}"#)], vec![call("read", r#"{"path":"two"}"#)]])
                .is_empty()
        );
    }

    #[test]
    fn three_occurrences_across_two_sessions_is_enough() {
        let one = vec![
            call("read", r#"{"path":"a"}"#),
            call("grep", r#"{"pattern":"x"}"#),
            call("read", r#"{"path":"b"}"#),
            call("grep", r#"{"pattern":"y"}"#),
        ];
        let two = vec![call("read", r#"{"path":"c"}"#), call("grep", r#"{"pattern":"z"}"#)];
        let found = rank(vec![one, two]);
        let seq =
            found.iter().find(|s| s.signature == "read(path) -> grep(pattern)").unwrap_or_else(|| panic!("{found:?}"));
        assert_eq!((seq.occurrences, seq.sessions), (3, 2));
    }

    #[test]
    fn a_one_session_loop_or_single_call_is_not_evidence() {
        let looped = (0..5).map(|_| call("bash", r#"{"command":"ls"}"#)).collect::<Vec<_>>();
        assert!(rank(vec![looped]).is_empty(), "one session is not recurrence");
        let a = vec![call("read", r#"{"path":"a"}"#), call("grep", r#"{"pattern":"x"}"#)];
        let b = vec![call("read", r#"{"path":"b"}"#), call("read", r#"{"path":"c"}"#)];
        let c = vec![call("read", r#"{"path":"d"}"#)];
        let found = rank(vec![a, b, c]);
        assert!(!found.iter().any(|s| s.signature == "read(path)"), "{found:?}");
    }

    #[test]
    fn failed_calls_and_internal_switches_are_skipped() {
        let entries = vec![journal::Entry {
            seq: 1,
            at_ms: 0,
            event: Event::Assistant {
                message: crate::llm::Message {
                    role: "assistant".into(),
                    content: None,
                    tool_calls: vec![crate::llm::ToolCall {
                        id: "c1".into(),
                        kind: "function".into(),
                        function: crate::llm::FunctionCall {
                            name: crate::tools::ENABLE_TOOLS.into(),
                            arguments: "{}".into(),
                        },
                        extra_content: None,
                    }],
                    ..crate::llm::Message::text("assistant", "")
                },
            },
        }];
        assert!(session_calls(&entries, &BTreeSet::new()).is_empty());
    }
}
