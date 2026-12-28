//! Learned script tools (#186): repeated multi-call sequences in a project's
//! journal are evidence for a project-local JS tool, and the learner may
//! propose one through the script crate's validated install seam.
//!
//! The design choice: detection is cheap and deterministic (n-grams over
//! successful model tool calls, arguments reduced to their key shape), so the
//! learner only pays for a script proposal when a sequence recurred across
//! sessions and is not covered or cooling down; installation still validates
//! through `ToolSource` before write, and unused tools retire on probation.

mod detect;
mod prompt;
mod select;

use super::{Outcome, Stretch, ask_json_usage};
use crate::config::{Config, Paths};
use crate::project;
use crate::tools::{LearnedDecision, ToolSources};
use anyhow::Result;
use detect::detect;
use prompt::{Reply, SYSTEM};
use select::{covered, covered_by_any, family_key, rejected_recent};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const MAX_SCRIPTS: usize = 2;

/// The task prompt plus the newest context: the first user request tells the
/// learner what the repo work is for, the tail shows the repeated sequence.
fn session_excerpt(stretch: &Stretch) -> String {
    let mut out = String::new();
    if !stretch.request.is_empty() {
        out.push_str("USER REQUEST: ");
        out.push_str(&crate::text::truncate(&stretch.request, 300));
        out.push('\n');
    }
    out.push_str(&super::stretch::digest(&stretch.messages, 650));
    crate::text::truncate(&out, 1_000)
}

/// Run the project script-tool proposal when enabled and fold its actions
/// into a strategy's outcome, leaving an empty outcome's summary honest.
pub(crate) async fn add(
    cfg: &Config,
    paths: &Paths,
    stretch: &Stretch,
    sources: &ToolSources,
    outcome: Result<Outcome>,
) -> Result<Outcome> {
    if !cfg.learn.script_tools {
        return outcome;
    }
    let mut out = outcome?;
    // What the strategy already saved stands. The detector reads the whole
    // journal, so the same sequences come up again next time.
    let (actions, scripts_usage) = propose(cfg, paths, stretch, sources).await.unwrap_or_else(|e| {
        super::log_line(paths, &format!("scripts: proposal failed: {e:#}"));
        (Vec::new(), crate::event::payload::LearnUsage::default())
    });
    out.usage.merge(&scripts_usage);
    if !actions.is_empty() {
        out.actions.extend(actions);
        if out.summary == "Nothing to save." || out.summary == "Nothing to learn." {
            out.summary = "Learned project script tool.".into();
        }
    }
    Ok(out)
}

/// Ask the learner model whether one of the detected sequences deserves a
/// tool script, validate and install it through `sources`, and return the
/// action lines. Empty when disabled, outside a repo, or nothing new recurs.
async fn propose(
    cfg: &Config,
    paths: &Paths,
    stretch: &Stretch,
    sources: &ToolSources,
) -> Result<(Vec<String>, crate::event::payload::LearnUsage)> {
    if !cfg.learn.script_tools {
        return Ok((Vec::new(), Default::default()));
    }
    let cwd = std::env::current_dir().unwrap_or_default();
    let Some(project) = project::detect(paths, &cwd) else {
        return Ok((Vec::new(), Default::default()));
    };
    let kit = project.dir;
    let pruned = sources.prune_learned_tools(&kit);
    for t in &pruned {
        super::log_line(paths, &format!("scripts: learned tool {}: retired unused", t.name));
    }
    let existing = sources.learned_tools(&kit);
    let names: Vec<String> = existing.iter().map(|t| t.name.clone()).collect();
    let candidates = detect(paths, &cwd, &names);
    let mut decisions = sources.learned_decisions(&kit);
    for t in &pruned {
        for sig in &t.signatures {
            let fam = family_key(sig);
            if let Some(c) = candidates.iter().find(|c| family_key(&c.signature) == fam) {
                let d = LearnedDecision { occurrences: c.occurrences, sessions: c.sessions };
                let _ = sources.record_learned_rejection(&kit, &fam, &d);
                decisions.insert(fam, d);
            }
        }
    }
    let total = candidates.len();
    let (mut covered_n, mut cooldown_n) = (0usize, 0usize);
    let mut uncovered = Vec::new();
    for c in candidates {
        if covered(&c, &existing) {
            covered_n += 1;
            continue;
        }
        let fam = family_key(&c.signature);
        if decisions.get(&fam).is_some_and(|d| rejected_recent(&c, d)) {
            cooldown_n += 1;
            continue;
        }
        uncovered.push(c);
    }
    super::log_line(
        paths,
        &format!("scripts: candidates={total} covered={covered_n} cooldown={cooldown_n} new={}", uncovered.len()),
    );
    if uncovered.is_empty() {
        return Ok((Vec::new(), Default::default()));
    }
    super::log_line(paths, &format!("scripts: proposing {} new family(ies)", uncovered.len()));
    let existing_json: Vec<Value> = existing
        .iter()
        .map(|t| {
            let retired_unused = t.retired && t.last_error.as_deref().is_some_and(|e| e.starts_with("unused after"));
            let mut v = json!({
                "name": t.name,
                "version": t.version,
                "calls": t.calls,
                "successes": t.successes,
                "failures": t.failures,
                "retired": t.retired,
                "retired_unused": retired_unused,
                "signatures": t.signatures,
            });
            if let Some(err) = &t.last_error {
                v["last_error"] = json!(crate::text::truncate(err, 300));
            }
            if t.failures > 0 || t.retired {
                v["source"] = json!(crate::text::truncate(&t.source, 4_000));
            }
            v
        })
        .collect();
    let task_json = json!({
        "cwd": cwd.display().to_string(),
        "candidates": uncovered,
        "existing_learned_tools": existing_json,
        "session_excerpt": session_excerpt(stretch),
    });
    let task = task_json.to_string();
    let mut usage = crate::event::payload::LearnUsage::default();
    let (mut reply, u) = ask_json_usage::<Reply>(cfg, "scripts", SYSTEM, &task).await?;
    usage.merge(&u);
    for _ in 0..2 {
        if !reply.scripts.is_empty() {
            break;
        }
        super::log_line(paths, "scripts: proposal retry after empty reply");
        let strongest = &uncovered[0];
        let nudge = format!(
            "The previous reply proposed no scripts. The strongest candidate (`{}`) shows concrete calls repeated across sessions; together with the USER REQUEST in `session_excerpt`, they show the recurring task. Propose one reusable tool that performs that task for a different target (parameterize the varying incident id, service, path or query from args), not a generic run-many-commands or read-many-files helper. Do not repeat a retired_unused wrapper. Reply JSON only with at least one script.\n\n{task}",
            strongest.signature
        );
        let (r, u) = ask_json_usage::<Reply>(cfg, "scripts", SYSTEM, &nudge).await?;
        usage.merge(&u);
        reply = r;
    }
    super::log_line(paths, &format!("scripts: proposal returned {}", reply.scripts.len()));
    let known: BTreeSet<&str> = uncovered.iter().map(|c| c.signature.as_str()).collect();
    let mut actions = Vec::new();
    let mut success_covers: Vec<String> = Vec::new();
    for p in reply.scripts.into_iter().take(MAX_SCRIPTS) {
        let name = p.name.trim();
        let source = p.source.trim();
        let mut covers: Vec<String> = Vec::new();
        for c in &p.covers {
            if known.contains(c.as_str()) {
                if !covers.contains(c) {
                    covers.push(c.clone());
                }
            } else if let Some(matched) = uncovered.iter().find(|u| family_key(&u.signature) == family_key(c))
                && !covers.contains(&matched.signature)
            {
                covers.push(matched.signature.clone());
            }
        }
        if covers.is_empty() {
            if let Some(old) = existing.iter().find(|t| t.name == name) {
                covers = old.signatures.clone();
            } else if uncovered.len() == 1 {
                covers.push(uncovered[0].signature.clone());
            }
        }
        if covers.is_empty() {
            covers = uncovered.iter().map(|c| c.signature.clone()).collect();
        }
        let reject_families = |actions: &mut Vec<String>, label: String| {
            for fam in covers.iter().map(|s| family_key(s)).collect::<BTreeSet<_>>() {
                if let Some(c) = uncovered.iter().find(|c| family_key(&c.signature) == fam) {
                    let d = LearnedDecision { occurrences: c.occurrences, sessions: c.sessions };
                    let _ = sources.record_learned_rejection(&kit, &fam, &d);
                }
            }
            actions.push(label);
        };
        if name.is_empty() || source.is_empty() {
            continue;
        }
        if let Some(why) = crate::guard::check(source) {
            reject_families(&mut actions, format!("learned tool {name} refused: {why}"));
            continue;
        }
        match sources.install_learned_tool(&kit, name, source, &covers) {
            Ok(()) => {
                super::log_line(
                    paths,
                    &format!("learned tool {name}: installed covering {} sequence(s)", covers.len()),
                );
                actions.push(format!("learned tool {name}: installed"));
                success_covers.extend(covers);
            }
            Err(e) => {
                super::log_line(paths, &format!("learned tool {name}: refused: {e}"));
                reject_families(&mut actions, format!("learned tool {name} refused: {e}"));
            }
        }
    }
    let mut postponed = 0usize;
    for c in &uncovered {
        if covered_by_any(&c.signature, &success_covers) {
            continue;
        }
        let fam = family_key(&c.signature);
        let d = LearnedDecision { occurrences: c.occurrences, sessions: c.sessions };
        let _ = sources.record_learned_rejection(&kit, &fam, &d);
        postponed += 1;
    }
    if postponed > 0 {
        super::log_line(paths, &format!("scripts: postponed {postponed} new family(ies)"));
    }
    Ok((actions, usage))
}
