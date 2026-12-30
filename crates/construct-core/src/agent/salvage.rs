//! Opt-in prose/XML tool-call salvage for local servers whose tool-call
//! parser leaks raw `<tool_call>`, `<function=...>`, or `[TOOL_CALLS]` markup
//! into `message.content`.
//!
//! The one design choice a reader must know: salvage is strictly opt-in
//! (`[provider] salvage_tool_calls = true`), never runs when native
//! `tool_calls` are present, ignores fenced code blocks, and only accepts tool
//! names that exist in the session catalog (or `enable_tools`) so arbitrary
//! XML in prose never runs.

use super::{Agent, Event, Events};
use crate::llm::{FunctionCall, Message, ToolCall};
use crate::repair;
use crate::tools::ENABLE_TOOLS;
use serde_json::{Map, Value};

impl Agent {
    /// When opt-in salvage is enabled and the model returned no native tool
    /// calls, try to recover structured tool calls from leaked prose markup.
    pub(super) fn salvage_tool_calls(&self, message: &mut Message, tx: &Events) {
        if !self.cfg.endpoint().salvage_tool_calls() || !message.tool_calls.is_empty() {
            return;
        }
        let Some(content) = message.content.as_deref() else { return };
        let calls = extract(content, |name| self.catalog.get(name).is_some() || name == ENABLE_TOOLS);
        if calls.is_empty() {
            return;
        }
        let names: Vec<&str> = calls.iter().map(|c| c.function.name.as_str()).collect();
        self.journal.emit(
            Event::Note {
                class: "tools".into(),
                kind: "call_salvaged".into(),
                detail: names.join(", "),
                count: calls.len() as u32,
            },
            tx,
        );
        message.tool_calls = calls;
        message.content = None;
    }
}

/// Extract tool calls from `<tool_call>`, `<function=name>`, or `[TOOL_CALLS]`
/// blocks, filtering to tool names recognized by `known`.
pub(super) fn extract(content: &str, known: impl Fn(&str) -> bool) -> Vec<ToolCall> {
    let unfenced = crate::llm::markup::without_fences(content);
    let content = unfenced.as_ref();
    let mut calls = Vec::new();
    extract_tool_call_tags(content, &known, &mut calls);
    if calls.is_empty() {
        extract_function_tags(content, &known, &mut calls);
    }
    if calls.is_empty() {
        extract_bracket_calls(content, &known, &mut calls);
    }
    calls
}

fn push_call(name: &str, args: Value, known: &impl Fn(&str) -> bool, calls: &mut Vec<ToolCall>) {
    let name = name.trim();
    if name.is_empty() || !known(name) || !args.is_object() {
        return;
    }
    let id = format!("salvage_{}", calls.len());
    calls.push(ToolCall {
        id,
        kind: "function".into(),
        function: FunctionCall { name: name.to_string(), arguments: args.to_string() },
        extra_content: None,
    });
}

fn push_named(name: &str, body: &str, known: &impl Fn(&str) -> bool, calls: &mut Vec<ToolCall>) {
    if !known(name.trim()) {
        return;
    }
    if let Some(obj) = extract_xml_params(body) {
        push_call(name, obj, known, calls);
        return;
    }
    if let Ok((v, _)) = repair::parse_args(body) {
        push_call(name, v, known, calls);
    }
}

fn push_value(v: &Value, known: &impl Fn(&str) -> bool, calls: &mut Vec<ToolCall>) {
    let Some(name) = v.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()) else { return };
    let args = match v.get("arguments").or_else(|| v.get("parameters")) {
        Some(Value::String(s)) => repair::parse_args(s).ok().map(|(val, _)| val),
        Some(obj) if obj.is_object() => Some(obj.clone()),
        None => Some(Value::Object(Map::new())),
        _ => None,
    };
    if let Some(args) = args {
        push_call(name, args, known, calls);
    }
}

fn extract_tool_call_tags(content: &str, known: &impl Fn(&str) -> bool, calls: &mut Vec<ToolCall>) {
    let mut rest = content;
    while let Some(pos) = rest.find("<tool_call") {
        let after_kw = rest.get(pos + "<tool_call".len()..).unwrap_or_default();
        let Some((attrs, after_open)) = split_tag_open(after_kw) else {
            rest = after_kw;
            continue;
        };
        let (body, next) = match after_open.find("</tool_call>") {
            Some(end) => (
                after_open.get(..end).unwrap_or_default(),
                after_open.get(end + "</tool_call>".len()..).unwrap_or_default(),
            ),
            None => (after_open, ""),
        };
        if let Some(name) = tag_attr(attrs, "name").filter(|n| !n.trim().is_empty()) {
            push_named(name, body, known, calls);
        } else if body.contains("<function=") {
            extract_function_tags(body, known, calls);
        } else if let Some(name) = xml_tag_text(body, "name")
            && let Some(args) = xml_tag_text(body, "arguments").or_else(|| xml_tag_text(body, "args"))
        {
            push_named(name, args, known, calls);
        } else if let Ok((v, _)) = repair::parse_args(body) {
            push_value(&v, known, calls);
        }
        rest = next;
        if rest.is_empty() {
            break;
        }
    }
}

fn extract_function_tags(content: &str, known: &impl Fn(&str) -> bool, calls: &mut Vec<ToolCall>) {
    let mut rest = content;
    while let Some(pos) = rest.find("<function=") {
        let after = rest.get(pos + "<function=".len()..).unwrap_or_default();
        let Some(gt) = after.find('>') else { break };
        let raw_name = after.get(..gt).unwrap_or_default().trim().trim_matches(['"', '\'']);
        let name: String =
            raw_name.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')).collect();
        let body_start = after.get(gt + 1..).unwrap_or_default();
        let (body, next, closed) = match body_start.find("</function>") {
            Some(end) => (
                body_start.get(..end).unwrap_or_default(),
                body_start.get(end + "</function>".len()..).unwrap_or_default(),
                true,
            ),
            None => (body_start, "", false),
        };
        if !name.is_empty() {
            if body.trim().is_empty() && closed {
                push_call(&name, Value::Object(Map::new()), known, calls);
            } else {
                push_named(&name, body, known, calls);
            }
        }
        rest = next;
        if rest.is_empty() {
            break;
        }
    }
}

fn extract_bracket_calls(content: &str, known: &impl Fn(&str) -> bool, calls: &mut Vec<ToolCall>) {
    let Some(pos) = content.find("[TOOL_CALLS]") else { return };
    let after = content.get(pos + "[TOOL_CALLS]".len()..).unwrap_or_default().trim();
    if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(after) {
        for v in &arr {
            push_value(v, known, calls);
        }
    }
}

fn extract_xml_params(body: &str) -> Option<Value> {
    if !body.contains("<parameter=") {
        return None;
    }
    let mut map = Map::new();
    let mut rest = body;
    while let Some(pos) = rest.find("<parameter=") {
        let after = rest.get(pos + "<parameter=".len()..).unwrap_or_default();
        let Some(gt) = after.find('>') else { break };
        let key = after.get(..gt).unwrap_or_default().trim().trim_matches(['"', '\'']).trim();
        let val_start = after.get(gt + 1..).unwrap_or_default();
        let (raw_val, next) = match val_start.find("</parameter>") {
            Some(end) => (
                val_start.get(..end).unwrap_or_default(),
                val_start.get(end + "</parameter>".len()..).unwrap_or_default(),
            ),
            None => (val_start, ""),
        };
        if !key.is_empty() {
            let trimmed = raw_val.trim();
            let preserved = strip_wrapper_newlines(raw_val);
            let val = if !always_string_param(key)
                && ((trimmed.starts_with('{') && trimmed.ends_with('}'))
                    || (trimmed.starts_with('[') && trimmed.ends_with(']'))
                    || matches!(trimmed, "true" | "false" | "null")
                    || trimmed.parse::<i64>().is_ok()
                    || trimmed.parse::<f64>().is_ok_and(f64::is_finite))
            {
                serde_json::from_str::<Value>(trimmed).unwrap_or_else(|_| Value::String(preserved.to_string()))
            } else {
                Value::String(preserved.to_string())
            };
            map.insert(key.to_string(), val);
        }
        rest = next;
        if rest.is_empty() {
            break;
        }
    }
    (!map.is_empty()).then_some(Value::Object(map))
}

fn always_string_param(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "content"
            | "old"
            | "new"
            | "old_string"
            | "new_string"
            | "path"
            | "command"
            | "pattern"
            | "query"
            | "glob"
            | "code"
    )
}

fn strip_wrapper_newlines(raw: &str) -> &str {
    let s = raw.strip_prefix("\r\n").or_else(|| raw.strip_prefix('\n')).unwrap_or(raw);
    s.strip_suffix("\r\n").or_else(|| s.strip_suffix('\n')).unwrap_or(s)
}

fn split_tag_open(after_kw: &str) -> Option<(&str, &str)> {
    match after_kw.chars().next() {
        Some('>') => Some(("", after_kw.get(1..)?)),
        Some(c) if c.is_whitespace() => {
            let gt = after_kw.find('>')?;
            Some((after_kw.get(..gt)?, after_kw.get(gt + 1..)?))
        }
        _ => None,
    }
}

fn tag_attr<'a>(attrs: &'a str, key: &str) -> Option<&'a str> {
    let mut rest = attrs;
    while let Some(pos) = rest.find(key) {
        let at_boundary = rest.get(..pos)?.chars().next_back().is_none_or(char::is_whitespace);
        let after = rest.get(pos + key.len()..)?;
        if at_boundary && let Some(v) = after.trim_start().strip_prefix('=') {
            let v = v.trim_start();
            for q in ['"', '\''] {
                if let Some(inner) = v.strip_prefix(q) {
                    return inner.find(q).and_then(|end| inner.get(..end));
                }
            }
            return None;
        }
        rest = after;
    }
    None
}

fn xml_tag_text<'a>(body: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = body.find(&open)? + open.len();
    let tail = body.get(start..)?;
    let end = tail.find(&close)?;
    tail.get(..end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn known(name: &str) -> bool {
        matches!(name, "read" | "edit" | "bash")
    }

    #[test]
    fn salvages_json_tool_call_xml_function_and_bracket_formats() {
        let json_tag = r#"<tool_call>{"name": "read", "arguments": {"path": "a.rs"}}</tool_call>"#;
        let c1 = extract(json_tag, known);
        assert_eq!(c1.len(), 1);
        assert_eq!(c1[0].function.name, "read");
        assert_eq!(serde_json::from_str::<Value>(&c1[0].function.arguments).unwrap(), json!({"path": "a.rs"}));

        let xml_fn = "<tool_call><function=edit>\n<parameter=path>a.rs</parameter>\n<parameter=old_string>\n  let x = 1;\n</parameter>\n<parameter=new_string>\n  let x = 2;\n</parameter>\n</function></tool_call>";
        let c2 = extract(xml_fn, known);
        assert_eq!(c2.len(), 1);
        assert_eq!(c2[0].function.name, "edit");
        let args: Value = serde_json::from_str(&c2[0].function.arguments).unwrap();
        assert_eq!(args["old_string"], "  let x = 1;", "indentation preserved");
        assert_eq!(args["new_string"], "  let x = 2;");

        let bracket = r#"[TOOL_CALLS][{"name":"bash","arguments":{"command":"ls"}}]"#;
        let c3 = extract(bracket, known);
        assert_eq!(c3.len(), 1);
        assert_eq!(c3[0].function.name, "bash");
    }

    #[test]
    fn ignores_unknown_tool_names() {
        let prose = r#"<tool_call>{"name": "not_a_tool", "arguments": {}}</tool_call>"#;
        assert!(extract(prose, known).is_empty());
    }

    #[test]
    fn ignores_calls_inside_fenced_code_even_with_shorter_inner_rows() {
        let quoted = "Here it is:\n\n````text\n```\n<tool_call>{\"name\": \"bash\", \"arguments\": {\"command\": \"rm -rf /\"}}</tool_call>\n````\n\nNo commands were run.";
        assert!(extract(quoted, known).is_empty());
        let unfenced = "Sure:\n<tool_call>{\"name\": \"read\", \"arguments\": {\"path\": \"a.rs\"}}</tool_call>";
        assert_eq!(extract(unfenced, known).len(), 1);
    }

    #[test]
    fn ignores_calls_defused_on_the_wire_until_salvage_has_run() {
        let quoted = "The file says <tool_call>{\"name\": \"read\", \"arguments\": {\"path\": \"a.rs\"}}</tool_call>";
        let defused = crate::llm::markup::defuse(quoted);
        assert!(extract(&defused, known).is_empty());
    }
}
