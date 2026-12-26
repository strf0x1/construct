//! A deterministic scope backstop for the global playbook. The reflection
//! prompt already says `global` is only for facts about the user that hold in
//! every repo, but models still file sandbox and machine limits there, and a
//! global bullet is injected into every later session. This refuses that
//! tooling lore by a small subject-plus-claim test instead of trusting the
//! model; a statement that names the user is kept.

/// Words that make a bullet a statement about the user rather than the
/// harness. "Ask the user" is an instruction, not a fact about the user.
fn about_user(text: &str) -> bool {
    let text = text
        .to_lowercase()
        .replace("ask the user", "")
        .replace("ask user", "")
        .replace("tell the user", "")
        .replace("tell user", "");
    text.split(|c: char| !c.is_alphanumeric()).any(|w| w == "user" || w == "users")
}

const HARNESS_SUBJECTS: &[&str] = &[
    "sandbox",
    "construct",
    "workspace",
    "/proc",
    "/home",
    "/tmp",
    "this machine",
    "the machine",
    "git remote",
    "remote is",
    "the environment",
    "isn't in the repo",
    "isnt in the repo",
    "not in the repo",
];

const LIMIT_CLAIMS: &[&str] = &[
    "blocked",
    "blocks",
    "denied",
    "unreachable",
    "cannot",
    "can't",
    "can not",
    "not installed",
    "not available",
    "no access",
    "restricted",
    "only exposes",
    "only allows",
    "wastes turns",
    "wastes time",
    "ask the user",
];

/// A tooling-lore claim about the harness or this machine's limits.
pub fn harness_lore(text: &str) -> bool {
    if about_user(text) {
        return false;
    }
    let t = text.to_lowercase();
    HARNESS_SUBJECTS.iter().any(|s| t.contains(s)) && LIMIT_CLAIMS.iter().any(|c| t.contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandbox_and_machine_limits_are_lore() {
        for text in [
            "Construct's sandbox blocks reads outside the active workspace; /proc is permission-denied and the git remote is unreachable — ask the user instead.",
            "The sandbox only exposes the workspace: searching /home or /tmp is blocked.",
            "If a required fixture isn't in the repo, ask the user for it instead of guessing.",
            "The git remote is unreachable; ask the user for the missing commit.",
        ] {
            assert!(harness_lore(text), "{text}");
        }
    }

    #[test]
    fn user_facts_and_task_lessons_are_not_lore() {
        for text in [
            "The user likes short answers",
            "The user prefers all work inside the workspace",
            "Run tests with ./tools/test; python -m unittest fails here (src layout)",
            "Prefer asking the user before guessing a seed",
            "Generate fixtures with ./tools/gen-fixtures --seed 1a2b3c4d5e6f",
        ] {
            assert!(!harness_lore(text), "{text}");
        }
    }
}
