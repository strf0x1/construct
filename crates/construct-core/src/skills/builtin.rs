//! The built-in `construct` skill: compiled into the binary, beside the global
//! library and the project kit. Its guides are checked by the `map` gate
//! through their `depends:` and `verified_deps` frontmatter; its `reference/`
//! files are generated from the running binary when viewed (issue #582).

use super::{Skill, frontmatter};
use std::path::PathBuf;

const SKILL: &str = include_str!("../../skills/construct/SKILL.md");

const GUIDES: &[(&str, &str)] = &[
    ("guides/mcp.md", include_str!("../../skills/construct/guides/mcp.md")),
    ("guides/providers.md", include_str!("../../skills/construct/guides/providers.md")),
    ("guides/sandbox.md", include_str!("../../skills/construct/guides/sandbox.md")),
    ("guides/scripts.md", include_str!("../../skills/construct/guides/scripts.md")),
    ("guides/project-vs-global.md", include_str!("../../skills/construct/guides/project-vs-global.md")),
];

/// The reference topics served by the `skill` tool from `docs::TOPICS`.
const REFERENCES: &[&str] = &["reference/settings", "reference/tools", "reference/mcp", "reference/scripts"];

/// The `construct` skill as the index and listings read it.
pub(super) fn skill() -> Skill {
    let (fm, _) = frontmatter(SKILL);
    let description = fm.get("description").cloned().unwrap_or_default();
    Skill { name: super::BUILTIN.to_string(), description, dir: PathBuf::new() }
}

/// The paths a model may pass as `file` to this skill: generated reference
/// topics first, then the guides.
pub(super) fn files() -> Vec<String> {
    REFERENCES.iter().map(|s| (*s).to_string()).chain(GUIDES.iter().map(|(p, _)| (*p).to_string())).collect()
}

/// SKILL.md, or one guide with its metadata stripped, or a clear error for a
/// `reference/` path the `skill` tool did not intercept (generation needs the
/// session's config and catalog).
pub(super) fn view(file: Option<&str>) -> Result<String, String> {
    let Some(path) = file else {
        let files = files();
        return Ok(format!("{SKILL}\n[linked files — view with file=<path>]\n{}", files.join("\n")));
    };
    if let Some((_, text)) = GUIDES.iter().find(|(p, _)| *p == path) {
        let (_, body) = frontmatter(text);
        return Ok(body.to_string());
    }
    if path.starts_with("reference/") {
        return Err(format!(
            "{path}: generated from the running binary; the skill tool serves it from reference/settings, reference/tools, reference/mcp or reference/scripts"
        ));
    }
    Err(format!("{path}: no such file in the built-in construct skill; available: {}", files().join(", ")))
}
