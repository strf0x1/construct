//! The curator: once the agent owns enough unpinned skills, one LLM pass
//! merges, retires and re-describes them, so the library stays small enough
//! to route over.
use super::prompts::CURATOR;
use super::{Outcome, learner, run_loop};
use crate::config::{Config, Paths};
use crate::llm::{self, Message};
use crate::memory::Store;
use crate::tools::{Group, ToolSources};
use anyhow::Result;
use std::fmt::Write as _;

const BLOAT_LINES: usize = 80;
const BLOAT_BYTES: usize = 3500;
const HEAVY_PATCHES: u32 = 3;

fn format_entry(name: &str, description: &str, u: &crate::skills::Usage, body: &str, now: u64) -> String {
    let lines = body.lines().count();
    let bytes = body.len();
    let mut flags = Vec::new();
    if lines > BLOAT_LINES || bytes > BLOAT_BYTES {
        flags.push("large");
    }
    if u.patches >= HEAVY_PATCHES {
        flags.push("heavily patched");
    }
    let idle = if u.last_used == 0 {
        "never".to_string()
    } else {
        format!("{}d ago", (now.saturating_sub(u.last_used)) / 86_400)
    };
    let flag_tag = if flags.is_empty() { String::new() } else { format!(" [{}]", flags.join(", ")) };
    format!(
        "- {name} (views {}, patches {}, {lines} lines, {bytes}B, last used {idle}){flag_tag}: {description}",
        u.views, u.patches
    )
}

/// `None` when there is too little to tend, or no skill tools in this build
/// (`sources`, as for `review`) to tend it with.
pub async fn curate(cfg: &Config, paths: &Paths, sources: &ToolSources) -> Result<Option<Outcome>> {
    let ep = cfg.endpoint_for(cfg.learn_model());
    let client = llm::Client::new(&ep, ep.key())?;
    let memory = Store::new(paths, &cfg.memory);
    let (_tx, rx) = tokio::sync::watch::channel(false);
    let (ctx, catalog) = learner(cfg, paths, memory, rx, sources)?;
    if !catalog.groups().contains(&Group::SkillWrite) {
        return Ok(None);
    }
    let skills = crate::skills::Library::new(paths);
    let usage = skills.usage();
    let outcomes: std::collections::HashMap<String, super::report::SkillOutcome> = {
        let cwd = std::env::current_dir().unwrap_or_default();
        let file = crate::journal::path(paths, &cwd);
        let db = file.exists().then(|| crate::journal::Journal::read_only(&file).ok()).flatten();
        let stack = crate::skills::Stack::new(paths, crate::project::detect(paths, &cwd).as_ref());
        super::report::skill_outcomes(db.as_ref(), &stack, &super::ledger(paths))
            .into_iter()
            .map(|o| (o.name.clone(), o))
            .collect()
    };
    let now = crate::clock::now();
    let mut listing = String::new();
    let mut n = 0;
    for s in skills.list() {
        if s.name == crate::skills::BUILTIN {
            continue;
        }
        let u = usage.get(&s.name).cloned().unwrap_or_default();
        if u.author != crate::skills::AGENT || u.pinned {
            continue;
        }
        n += 1;
        let body = std::fs::read_to_string(s.dir.join("SKILL.md")).unwrap_or_default();
        let mut entry = format_entry(&s.name, &s.description, &u, &body, now);
        if let Some(o) = outcomes.get(&s.name) {
            entry.push_str(&format!(
                " outcome: {} (loaded {}, recurrences {})",
                o.verdict.label(),
                o.loaded_sessions,
                o.recurrences_after
            ));
        }
        let _ = writeln!(listing, "{entry}");
    }
    if n < 3 {
        return Ok(None);
    }
    let defs = catalog.definitions(&[Group::Skills, Group::SkillWrite]);
    let out = run_loop(
        &client,
        &cfg.wire_id(cfg.learn_model()),
        "curator",
        &ctx,
        &catalog,
        vec![Message::system(CURATOR), Message::user(listing)],
        &defs,
        16,
    )
    .await?;
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(patches: u32) -> crate::skills::Usage {
        crate::skills::Usage { patches, ..Default::default() }
    }

    #[test]
    fn format_entry_reports_size_and_flags_large_or_heavily_patched_skills() {
        let small_body = format!("{}\n", (0..10).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n"));
        let small = format_entry("tally", "desc", &usage(1), &small_body, 0);
        // Normalize byte count expectation by recomputing from the body used.
        assert!(small.contains("10 lines,"), "{small}");
        assert!(!small.contains('['), "{small}");
        let body = (0..10).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
        assert!(small.contains(&format!("{}B", small_body.len())), "{small}");
        let heavy = format_entry("tally", "desc", &usage(3), &body, 0);
        assert!(heavy.contains("[heavily patched]"), "{heavy}");
        let large_body = (0..85).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
        let large = format_entry("tally", "desc", &usage(1), &large_body, 0);
        assert!(large.contains("[large]"), "{large}");
        let both = format_entry("tally", "desc", &usage(4), &large_body, 0);
        assert!(both.contains("[large, heavily patched]"), "{both}");
    }
}
