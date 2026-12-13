//! A tool that worked in a session and then failed hit a transient fault, not
//! a rule about the tool. The reflection sees each tool's record
//! (`evidence::records`) and is told so; this is the backstop for when it
//! writes the rule anyway: an added or updated bullet that calls such a tool
//! broken ("the `bash` tool never works here") is refused, whatever the
//! learner model said (ADR 0088). It matches the claim right after the tool's
//! name, so a lesson that only mentions the tool ("in bash, docker is
//! missing") stays.
use super::evidence;
use super::playbook::Delta;
use crate::llm::Message;

/// Words that may sit between a tool's name and the claim: "the `bash` tool
/// never works", "bash calls always fail".
const FILLER: &[&str] = &["tool", "tools", "call", "calls", "command", "commands", "still", "just", "simply"];

/// A claim that a tool is broken, as it starts right after the tool's name
/// (lowercased, apostrophes dropped).
const BROKEN: &[&str] = &[
    "never work",
    "never run",
    "never succeed",
    "always fail",
    "always error",
    "always return",
    "doesnt work",
    "does not work",
    "dont work",
    "do not work",
    "wont work",
    "will not work",
    "cannot run",
    "cant run",
    "cannot be used",
    "cant be used",
    "is broken",
    "are broken",
    "is unusable",
    "is unavailable",
    "is not available",
    "isnt available",
    "fails every",
    "fails on every",
    "fails here",
    "fails in this",
];

/// Drop the adds and updates in `d` that call a tool broken although it
/// worked in `messages`; returns a log line for each one refused.
pub fn refuse(d: &mut Delta, messages: &[Message]) -> Vec<String> {
    let worked: Vec<String> =
        evidence::records(messages).into_iter().filter(|r| r.worked > 0).map(|r| r.name).collect();
    if worked.is_empty() {
        return Vec::new();
    }
    let mut log = Vec::new();
    let mut check = |text: &str| match overreach(text, &worked) {
        Some(tool) => {
            log.push(format!("refused: calls {tool} broken, but it worked this session"));
            false
        }
        None => true,
    };
    d.add.retain(|a| check(&a.text));
    d.update.retain(|u| check(&u.text));
    log
}

/// The tool in `worked` that `text` says is broken, if any.
fn overreach<'a>(text: &str, worked: &'a [String]) -> Option<&'a str> {
    let words: Vec<String> = text
        .to_lowercase()
        .replace(['\'', '\u{2019}'], "")
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .map(String::from)
        .collect();
    worked.iter().map(String::as_str).find(|tool| {
        let tool = tool.to_lowercase();
        words.iter().enumerate().filter(|(_, w)| **w == tool).any(|(i, _)| {
            let rest: Vec<&str> =
                words.iter().skip(i + 1).map(String::as_str).skip_while(|w| FILLER.contains(w)).take(4).collect();
            let rest = rest.join(" ");
            BROKEN.iter().any(|b| rest.starts_with(b))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worked() -> Vec<String> {
        vec!["bash".into(), "read".into()]
    }

    #[test]
    fn a_claim_that_a_working_tool_is_broken_is_caught() {
        for text in [
            "The `bash` tool never works in this workspace — every call returns `spawn failed`; use grep instead.",
            "bash calls always fail here",
            "Bash doesn't work in this repo",
            "The bash tool is broken; use read",
        ] {
            assert_eq!(overreach(text, &worked()), Some("bash"), "{text}");
        }
    }

    #[test]
    fn a_lesson_that_only_mentions_the_tool_stays() {
        for text in [
            "Run tests with ./tools/test; python -m unittest fails here (src layout)",
            "In bash, docker doesn't work on this box: use podman",
            "Read the CHANGELOG before every release",
            "The grep tool never works here",
        ] {
            assert_eq!(overreach(text, &worked()), None, "{text}");
        }
    }
}
