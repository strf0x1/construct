//! The review pass: one LLM turn over a session digest that may only touch
//! memory and skills. Skills come from recurrence, not from one session.
use super::gate::skills_loaded;
use super::ledger::{append_ledger, ledger, observe, recurrences};
use super::prompts::{CORRECTIONS_FOCUS, MEMORY_FOCUS, NOTHING, SKILL_FOCUS, SYSTEM};
use super::{Kind, Outcome, Stretch, learner, run_loop};
use crate::config::{Config, Paths};
use crate::llm::{self, Message};
use crate::memory::Store;
use crate::tools::{Group, ToolSources};
use anyhow::Result;
use std::fmt::Write as _;
use std::sync::Arc;

/// A review in a build without the memory and skill tools (#271).
const NO_TOOLS: &str = "Nothing learned: this build has no memory or skill tools.";

/// Run one review over `stretch`. Returns what changed.
///
/// Skills are written from recurrence, not from one session: what this
/// session taught goes into the observation ledger first, and a new skill is
/// only written when the same problem class has come up in another session
/// too. A skill that was loaded and turned out wrong can be patched at once.
///
/// `sources` are the binary's tool sources: the memory and skill tools the
/// review writes with come from them. A build without either has nothing to
/// write with, and the review ends before any model call.
pub async fn review(
    cfg: &Config,
    paths: &Paths,
    session: &str,
    stretch: &Stretch,
    kind: Kind,
    sources: &ToolSources,
) -> Result<Outcome> {
    let outcome = review_one(cfg, paths, session, stretch, kind, sources).await;
    super::scripts::add(cfg, paths, stretch, sources, outcome).await
}

async fn review_one(
    cfg: &Config,
    paths: &Paths,
    session: &str,
    stretch: &Stretch,
    kind: Kind,
    sources: &ToolSources,
) -> Result<Outcome> {
    let ep = cfg.endpoint_for(cfg.learn_model());
    let client = llm::Client::new(&ep, ep.key())?;
    let cwd = std::env::current_dir().unwrap_or_default();
    let memory = Store::new(paths, &cfg.memory).with_project(paths, &cwd);
    let mem_block = memory.prompt_block();
    let skills = memory.skills(paths);
    let (_tx, rx) = tokio::sync::watch::channel(false);
    let (ctx, catalog) = learner(cfg, paths, memory, rx, sources)?;
    let ctx = ctx.with_learner_skill_cap();
    if !catalog.groups().iter().any(|g| matches!(g, Group::Memory | Group::SkillWrite)) {
        return Ok(Outcome::empty(NO_TOOLS));
    }
    let ctx = Arc::new(ctx);
    let wants_memory = matches!(kind, Kind::Memory | Kind::Both);
    let mut ledger_note = Vec::new();

    let loaded = skills_loaded(&stretch.messages);
    // Observe whenever the gate fired: a procedure the user had to supply
    // reads as a preference to the gate, but it is exactly what recurs.
    let observe_usage;
    let recurring = {
        let prior = ledger(paths);
        let (new, u) = observe(cfg, stretch, session).await.unwrap_or_else(|e| {
            super::log_line(paths, &format!("session {session}: no observations: {e:#}"));
            (Vec::new(), crate::event::payload::LearnUsage::default())
        });
        observe_usage = u;
        append_ledger(paths, &new);
        for o in &new {
            ledger_note.push(format!("ledger: {}", o.problem_class));
        }
        recurrences(cfg, &new, &prior).await
    };
    let skills_ok = !loaded.is_empty() || !recurring.is_empty();
    if !wants_memory && !skills_ok {
        let summary = if ledger_note.is_empty() {
            "Nothing to save.".to_string()
        } else {
            format!("Recorded {} observation(s); a skill is written if they recur.", ledger_note.len())
        };
        return Ok(Outcome { summary, actions: ledger_note, usage: observe_usage });
    }

    let lib: Vec<_> =
        crate::skills::Library::new(paths).list().into_iter().filter(|s| s.name != crate::skills::BUILTIN).collect();
    let mut task = String::new();
    let _ = writeln!(task, "<session>\n{}\n</session>\n", stretch.digest(60_000));
    let corrections = cfg.learn.strategy == super::CORRECTIONS;
    if corrections {
        let ev = super::evidence::section(&stretch.messages);
        if !ev.is_empty() {
            let _ = writeln!(task, "{ev}");
        }
    }
    let _ = writeln!(task, "Current memory:{}", if mem_block.is_empty() { " (empty)" } else { &mem_block });
    let project_lib: Vec<_> = skills
        .kit()
        .map(|k| k.list())
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.name != crate::skills::BUILTIN)
        .collect();
    if lib.is_empty() && project_lib.is_empty() {
        let _ = writeln!(task, "\nSkill library: empty.");
    } else {
        let _ = writeln!(task, "\nSkill library:");
        for k in &project_lib {
            let _ = writeln!(task, "- {} (this project): {}", k.name, k.description);
        }
        for s in &lib {
            let _ = writeln!(task, "- {}: {}", s.name, s.description);
        }
    }
    let _ = writeln!(task);
    if wants_memory {
        let _ = writeln!(task, "{MEMORY_FOCUS}\n");
        if corrections {
            let _ = writeln!(task, "{CORRECTIONS_FOCUS}\n");
        }
    }
    if skills_ok {
        let _ = writeln!(task, "{SKILL_FOCUS}\n");
        if recurring.is_empty() {
            let _ = writeln!(
                task,
                "Only patch the skills loaded this session ({}); don't create new skills. Anything else this session taught is already recorded and will become a skill if it recurs.\n",
                loaded.join(", ")
            );
        } else {
            let _ = writeln!(
                task,
                "RECURRING PROBLEMS: these came up in more than one session, so they have earned a skill. Write or patch one class-level skill per problem class (fold it into an existing skill when one covers the territory). Use scope 'project' when every occurrence is in the same repo and the fix only makes sense there; 'global' when it is a method that carries across repos. When patching, add only what this evidence shows, never advice about today's task."
            );
            for (o, earlier) in &recurring {
                for e in std::iter::once(o).chain(earlier) {
                    let _ = writeln!(
                        task,
                        "- [session {} · repo {}] {}: {} | fix: {} | evidence: {}",
                        e.session,
                        e.cwd,
                        e.problem_class,
                        e.summary,
                        e.fix,
                        crate::text::truncate(&e.evidence, 300)
                    );
                }
            }
            if !loaded.is_empty() {
                let _ = writeln!(task, "You may also patch the skills loaded this session ({}).", loaded.join(", "));
            }
            let _ = writeln!(task, "Don't create skills for anything else.\n");
        }
    }
    let _ = writeln!(task, "{NOTHING}");

    let mut groups = vec![];
    if wants_memory {
        groups.push(Group::Memory);
    }
    if skills_ok {
        groups.extend([Group::Skills, Group::SkillWrite]);
    }
    let defs = catalog.definitions(&groups);
    let mut out = run_loop(
        &client,
        &cfg.wire_id(cfg.learn_model()),
        "review",
        &ctx,
        &catalog,
        vec![Message::system(SYSTEM), Message::user(task)],
        &defs,
        10,
    )
    .await?;
    ledger_note.append(&mut out.actions);
    out.actions = ledger_note;
    out.usage.merge(&observe_usage);
    Ok(out)
}
