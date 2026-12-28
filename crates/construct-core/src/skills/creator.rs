//! The manual `/skill-creator` guide: a built-in skill workflow compiled
//! into the binary like `builtin.rs`, but intentionally kept out of
//! `Stack::all()` so it adds zero bytes to the first-request system prompt.
//! The agent reaches it only through `Agent::invoke_as`.

pub const CREATOR: &str = "skill-creator";

pub const DEFAULT_PROMPT: &str = "Help me create a construct skill. If we just worked through a repeatable procedure in this session, propose wrapping it as a skill; otherwise ask a few brief questions to design one.";

pub fn body() -> &'static str {
    include_str!("../../skills/skill-creator/SKILL.md")
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::frontmatter;

    #[test]
    fn creator_skill_has_valid_frontmatter_and_passes_guard() {
        let (fm, _) = frontmatter(body());
        assert_eq!(fm.get("name").map(String::as_str), Some(CREATOR));
        let description = fm.get("description").expect("description");
        assert!(!description.is_empty() && description.len() <= 300, "{description:?}");
        assert_eq!(crate::guard::check(body()), None);
        assert!(body().contains("skill_manage"));
        assert!(body().contains("project"));
        assert!(body().contains("global"));
        assert!(!body().contains("~/.claude"));
        assert!(!body().contains("AskUserQuestion"));
    }
}
