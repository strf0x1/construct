//! The requests each probe sends. The one choice to know: a template probe
//! sends the same conversation twice, with and without one long text, and
//! compares the prompt tokens; a control puts that text in a user message,
//! which every template keeps.

use super::verdict;
use super::{Finding, Patient, Status};
use crate::config::Effort;
use crate::llm::{Completion, FunctionCall, Message, ToolCall};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

/// Output for a request only its prompt matters to.
const BRIEF: u32 = 8;
/// Output for a short answer with some thinking before it.
const ANSWER: u32 = 1024;
/// The cap a long tool call is written into.
const CUT: u32 = 800;
const QUESTION: &str = "What is 17 * 23?";

type Reply = Result<Completion, String>;

/// A plain answer: whether the server works at all, and how it sends thinking.
pub(super) async fn reply(p: &mut Patient<'_>) -> Result<(Completion, Finding), Finding> {
    let c = p
        .ask(&[Message::user(QUESTION)], &[], ANSWER, Effort::Default)
        .await
        .map_err(|e| Finding::new("reply", Status::Fail, e))?;
    let m = &c.message;
    let f = if thought(&c) && m.reasoning_field.is_none() && m.reasoning_details.is_none() {
        Finding::new(
            "reply",
            Status::Warn,
            "thinking arrives inline in the answer, not in its own field, so construct cannot send it back",
        )
    } else {
        Finding::new("reply", Status::Ok, if thought(&c) { "answers, with its thinking apart" } else { "answers" })
    };
    Ok((c, f))
}

fn thought(c: &Completion) -> bool {
    c.message.reasoning.as_deref().is_some_and(|r| !r.trim().is_empty()) || c.message.reasoning_details.is_some()
}

/// Whether asking for no thinking stops it (ADR 0082).
pub(super) async fn thinking_switch(p: &mut Patient<'_>, first: &Completion) -> Finding {
    if !thought(first) {
        return Finding::new("thinking", Status::Unknown, "the model did not think, so there is nothing to turn off");
    }
    let ask = [Message::user(QUESTION)];
    // A server that rejects the field did not turn thinking off either.
    let configured = p.ask(&ask, &[], ANSWER, Effort::None).await.map_or(true, |c| thought(&c));
    let mut template = None;
    if configured && !p.client.provider.template_thinking {
        p.client.provider.template_thinking = true;
        template = Some(p.ask(&ask, &[], ANSWER, Effort::None).await.map_or(true, |c| thought(&c)));
        p.client.provider.template_thinking = false;
    }
    verdict::thinking(configured, template)
}

pub(super) fn tool(name: &str, description: &str, args: &[&str]) -> Value {
    let props: serde_json::Map<String, Value> =
        args.iter().map(|a| (a.to_string(), json!({ "type": "string" }))).collect();
    json!({ "type": "function", "function": { "name": name, "description": description,
        "parameters": { "type": "object", "properties": props, "required": args } } })
}

/// A round of the model's: one tool call, with `thinking` as `like` carried it.
fn round(like: &Message, thinking: Option<&str>, arg: &str) -> [Message; 2] {
    let call = ToolCall {
        id: "call_1".into(),
        kind: "function".into(),
        function: FunctionCall { name: "lookup".into(), arguments: json!({ "topic": arg }).to_string() },
        extra_content: None,
    };
    let asked = Message {
        content: None,
        tool_calls: vec![call],
        reasoning: thinking.map(String::from),
        reasoning_field: like.reasoning_field.clone(),
        ..Message::text("assistant", "")
    };
    [asked, Message::tool("call_1", "It is blue.")]
}

/// What the chat template keeps of the conversation: past tool calls, and
/// past reasoning with and without a reminder after it.
pub(super) async fn template(p: &mut Patient<'_>, first: &Completion) -> Vec<Finding> {
    let long = "The marker word is heliotrope. ".repeat(40);
    let tools = [tool("lookup", "Look a topic up.", &["topic"])];
    let ask = "What colour is it?";
    let (like, user) = (&first.message, Message::user(ask));
    let talk = |thinking: Option<&str>, arg: &str, nudge: bool| {
        let mut m = vec![user.clone()];
        m.extend(round(like, thinking, arg));
        m.extend(nudge.then(|| Message::user("<system-reminder>\nKeep going.\n</system-reminder>")));
        m
    };
    let count = async |p: &mut Patient<'_>, m: Vec<Message>| -> Result<u64, String> {
        p.ask(&m, &tools, BRIEF, Effort::Default).await.map(|c| c.usage.prompt_tokens)
    };
    let counted: Result<Vec<Finding>, String> = async {
        let short = count(p, vec![user.clone()]).await?;
        let control = count(p, vec![Message::user(format!("{ask} {long}"))]).await?.saturating_sub(short);
        let base = count(p, talk(None, "it", false)).await?;
        let args = count(p, talk(None, &long, false)).await?;
        let mut found = vec![verdict::history(verdict::arrived(base, args, control))];
        if like.reasoning_field.is_none() {
            let why = "the model sent no reasoning field, so construct sends none back";
            found.push(Finding::new("reasoning", Status::Unknown, why));
            return Ok(found);
        }
        let plain = verdict::arrived(base, count(p, talk(Some(&long), "it", false)).await?, control);
        let nudged = match plain {
            Some(true) => {
                let base = count(p, talk(None, "it", true)).await?;
                verdict::arrived(base, count(p, talk(Some(&long), "it", true)).await?, control)
            }
            other => other,
        };
        found.push(verdict::reasoning(plain, nudged));
        Ok(found)
    }
    .await;
    counted.unwrap_or_else(|e| vec![Finding::new("history", Status::Fail, format!("a tool round is refused: {e}"))])
}

/// Whether a tool call cut off at the output limit is reported as one.
pub(super) async fn cut_off(p: &mut Patient<'_>) -> Finding {
    let tools = [tool("save_note", "Save a note.", &["text"])];
    let ask = "Save a note whose text is the whole numbers from 1 to 900, one per line. Write out every number.";
    let reply: Reply = p.ask(&[Message::user(ask)], &tools, CUT, Effort::None).await;
    match reply {
        Ok(c) => verdict::cut_off(
            !c.message.tool_calls.is_empty(),
            &c.finish_reason,
            c.usage.completion_tokens,
            u64::from(CUT),
            p.max_tokens.is_some(),
        ),
        Err(e) => Finding::new("cut-off", Status::Fail, e),
    }
}

/// Whether the next turn reuses this one's prompt. The run's own first line
/// makes the first turn cold; the control changes that line.
pub(super) async fn cache(p: &mut Patient<'_>) -> Finding {
    let run = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let body: String = (0..160).map(|i| format!("Rule {i}: item {i} goes on shelf {}.\n", i * 7 % 31)).collect();
    let system = |tag: &str| Message::system(format!("Run {tag}{run}.\n{body}"));
    let (one, two) = (Message::user("Where does item 3 go?"), Message::user("And item 4?"));
    let turns = [
        vec![system("a"), one.clone()],
        vec![system("a"), one.clone(), Message::text("assistant", "Shelf 21."), two],
        vec![system("b"), one],
    ];
    let mut seen = vec![];
    for messages in &turns {
        match p.ask(messages, &[], BRIEF, Effort::Default).await {
            Ok(c) => seen.push(c.usage),
            Err(e) => return Finding::new("cache", Status::Fail, e),
        }
    }
    let [first, warm, changed] = &seen[..] else {
        return Finding::new("cache", Status::Unknown, "not measured");
    };
    verdict::cache(first.prompt_tokens, warm.cached_tokens, changed.cached_tokens)
}
