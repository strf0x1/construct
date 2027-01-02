//! Whether tool calls survive the trip from the model's own syntax to JSON.
//! The one choice to know: these need the model to cooperate, so each asks for
//! text it only has to copy, and a reply that merely differs is `unknown`;
//! only damage a parser does (a broken, cut or retyped argument) is a fault.

use super::probes::tool;
use super::{Finding, Patient, Status};
use crate::config::Effort;
use crate::llm::{Completion, Message};
use serde_json::{Value, json};

/// Output for a call of a few lines.
const CALL: u32 = 1024;
const TOPICS: [&str; 3] = ["cats", "dogs", "birds"];
/// What JSON and a shell-like parser could trip on.
const PLAIN: &str = "  s = \"a\\n\\t\" + 'q'\n\n\tif x < 3 && y > \"é\":\n      print(f\"{s}\")\n";
/// The tags common models write their calls in, as file content.
const TAGS: &str = "a = \"</arg_value>\"\nb = \"\"\"\n</parameter>\n</function>\n</tool_call>\n\"\"\"\nc = 1\n";

/// How a text the model was told to copy came back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Copied {
    Exact,
    /// The arguments are not JSON, or stop partway through the text.
    Damaged,
    /// Something else, which may be the model's doing; or no call at all.
    Unclear,
}

fn copied(want: &str, finish: &str, args: Option<&str>) -> Copied {
    let Some(args) = args.filter(|_| finish != "length") else {
        return Copied::Unclear;
    };
    let Ok(args) = serde_json::from_str::<Value>(args) else {
        return Copied::Damaged;
    };
    // Models drop a final newline on their own.
    let want = want.trim_end();
    match args["content"].as_str().map(str::trim_end) {
        Some(got) if got == want => Copied::Exact,
        Some(got) if want.starts_with(got) => Copied::Damaged,
        _ => Copied::Unclear,
    }
}

fn judge_arguments(plain: Copied, tags: Copied) -> Finding {
    let f = |status, detail: &str| Finding::new("arguments", status, detail);
    match (plain, tags) {
        (Copied::Damaged, _) => {
            f(Status::Fail, "text with quotes, backslashes and newlines arrives damaged, so files are written wrong")
        }
        (Copied::Exact, Copied::Damaged) => {
            f(Status::Warn, "text holding a tool-call tag ends the call early, so a file with one in it is cut short")
        }
        (Copied::Exact, Copied::Exact) => f(Status::Ok, "text in a tool call arrives exactly as written"),
        _ => f(Status::Unknown, "the model did not copy the text this needs"),
    }
}

/// Whether a file's text arrives as the model wrote it.
pub(super) async fn arguments(p: &mut Patient<'_>) -> Finding {
    let tools = [tool("write_file", "Write a file, exactly as given.", &["path", "content"])];
    let mut seen = [Copied::Unclear; 2];
    for (slot, text) in seen.iter_mut().zip([PLAIN, TAGS]) {
        let ask = format!(
            "Write the file a.txt with exactly the text between the BEGIN and END lines, leading spaces included.\nBEGIN\n{text}END"
        );
        match p.ask(&[Message::user(ask)], &tools, CALL, Effort::None).await {
            Ok(c) => *slot = copied(text, &c.finish_reason, first_args(&c)),
            Err(e) => return Finding::new("arguments", Status::Fail, e),
        }
    }
    judge_arguments(seen[0], seen[1])
}

fn first_args(c: &Completion) -> Option<&str> {
    c.message.tool_calls.first().map(|t| t.function.arguments.as_str())
}

/// Whether several calls in one reply all arrive.
pub(super) async fn parallel(p: &mut Patient<'_>) -> Finding {
    let tools = [tool("find", "Find a topic.", &["topic"])];
    let ask = format!("Find {}. Make all three calls at once, in one reply.", TOPICS.join(", "));
    match p.ask(&[Message::user(ask)], &tools, CALL, Effort::None).await {
        Ok(c) => {
            let args: Vec<&str> = c.message.tool_calls.iter().map(|t| t.function.arguments.as_str()).collect();
            judge_parallel(&args, c.message.content.as_deref().unwrap_or_default())
        }
        Err(e) => Finding::new("parallel", Status::Fail, e),
    }
}

fn judge_parallel(args: &[&str], text: &str) -> Finding {
    let f = |status, detail: &str| Finding::new("parallel", status, detail);
    let arrived = |topic: &&str| {
        args.iter().any(|a| serde_json::from_str::<Value>(a).is_ok_and(|v| v["topic"].as_str() == Some(*topic)))
    };
    if TOPICS.iter().all(arrived) {
        return f(Status::Ok, "several tool calls in one reply all arrive");
    }
    if text.contains("<tool_call") || text.contains("<function=") || text.contains("[TOOL_CALLS]") {
        return f(Status::Fail, "tool calls arrive as plain text: the server did not parse them")
            .suggest("salvage_tool_calls = true");
    }
    f(Status::Unknown, "the model did not make three calls at once")
}

/// Whether the types a tool declares are kept.
pub(super) async fn types(p: &mut Patient<'_>) -> Finding {
    let tools = [json!({ "type": "function", "function": {
        "name": "store", "description": "Store a record.",
        "parameters": { "type": "object", "required": ["code", "label", "count"], "properties": {
            "code": { "type": "string" },
            "label": { "anyOf": [{ "type": "string" }, { "type": "null" }] },
            "count": { "type": "integer" } } } } })];
    let ask = "Store a record with code set to the string \"42\", label set to the string \"42\" and count 42.";
    match p.ask(&[Message::user(ask)], &tools, CALL, Effort::None).await {
        Ok(c) => judge_types(first_args(&c).and_then(|a| serde_json::from_str(a).ok()).as_ref()),
        Err(e) => Finding::new("types", Status::Fail, e),
    }
}

fn judge_types(args: Option<&Value>) -> Finding {
    let f = |status, detail: &str| Finding::new("types", status, detail);
    let Some(args) = args.filter(|a| ["code", "label", "count"].iter().all(|k| !a[*k].is_null())) else {
        return f(Status::Unknown, "the model did not make the call this needs");
    };
    if args["code"].is_number() {
        f(Status::Fail, "text that looks like a number arrives as one, so tools that want text refuse it")
    } else if args["count"].is_string() {
        f(Status::Fail, "numbers arrive as text, so tools that want a number refuse them")
    } else if args["label"].is_number() {
        f(
            Status::Warn,
            "text that looks like a number arrives as one where a tool also allows null; MCP tools with optional text may refuse it",
        )
    } else {
        f(Status::Ok, "arguments keep the types their tool declares")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_parsers_damage_is_a_fault() {
        let args = |text: &str| json!({ "path": "a.txt", "content": text }).to_string();
        let seen = |finish: &str, a: &str| copied(TAGS, finish, Some(a));
        assert_eq!(seen("tool_calls", &args(TAGS)), Copied::Exact);
        assert_eq!(seen("tool_calls", &args(TAGS.trim_end())), Copied::Exact);
        // Both seen from Hy4.1 Flash on 2027-01-01, for its own tags.
        assert_eq!(seen("tool_calls", &args("a = \"")), Copied::Damaged);
        assert_eq!(seen("stop", r#"{"path":"a.txt","content":"a = "#), Copied::Damaged);
        assert_eq!(seen("tool_calls", &args("a = 1")), Copied::Unclear, "the model's own mistake");
        assert_eq!(seen("length", r#"{"path":"a.txt","content":"a = "#), Copied::Unclear);
        assert_eq!(copied(TAGS, "stop", None), Copied::Unclear);

        let status = |a, b| judge_arguments(a, b).status;
        assert_eq!(status(Copied::Exact, Copied::Exact), Status::Ok);
        assert_eq!(status(Copied::Exact, Copied::Damaged), Status::Warn);
        assert_eq!(status(Copied::Damaged, Copied::Exact), Status::Fail);
        assert_eq!(status(Copied::Unclear, Copied::Damaged), Status::Unknown);
        assert_eq!(status(Copied::Exact, Copied::Unclear), Status::Unknown);
    }

    #[test]
    fn a_retyped_argument_is_named_by_which_one() {
        let status = |v: Value| judge_types(Some(&v)).status;
        assert_eq!(status(json!({ "code": "42", "label": "42", "count": 42 })), Status::Ok);
        assert_eq!(status(json!({ "code": "42", "label": 42, "count": 42 })), Status::Warn);
        assert_eq!(status(json!({ "code": 42, "label": 42, "count": 42 })), Status::Fail);
        assert_eq!(status(json!({ "code": "42", "label": "42", "count": "42" })), Status::Fail);
        assert_eq!(status(json!({ "code": "42", "count": 42 })), Status::Unknown);
        assert_eq!(judge_types(None).status, Status::Unknown);
    }

    #[test]
    fn calls_left_in_the_text_are_told_from_calls_not_made() {
        let all = [r#"{"topic":"birds"}"#, r#"{"topic":"cats"}"#, r#"{"topic":"dogs"}"#];
        assert_eq!(judge_parallel(&all, "").status, Status::Ok);
        assert_eq!(judge_parallel(&all[..1], "").status, Status::Unknown);
        let leaked = judge_parallel(&all[..1], "<tool_call>find");
        assert_eq!((leaked.status, leaked.suggest), (Status::Fail, Some("salvage_tool_calls = true")));
    }
}
