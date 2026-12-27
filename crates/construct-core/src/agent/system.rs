//! The system prompt and tool surface a session starts with, from its config.
//!
//! The one design choice a reader must know: a live session and `preview`
//! (`construct prompt`) go through the same functions, and `preview` needs no
//! key, writes no journal and starts no MCP server.

use super::groups;
use crate::config::{Config, Paths};
use crate::memory::Store;
use crate::permission::PolicyTools;
use crate::prompt::Prompt;
use crate::tools::{Catalog, Deck, Group, ToolSources};
use anyhow::Result;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

pub(super) fn prompt(
    cfg: &Config,
    paths: &Paths,
    cwd: &Path,
    memory: &Store,
    named: &PolicyTools,
    peer_id: Option<&str>,
    git: Option<&str>,
) -> Prompt {
    crate::prompt::build(
        cwd,
        memory,
        &memory.skills(paths),
        &cfg.learn.strategy,
        tool_names(named),
        cfg.tools.search_tool(),
        &cfg.sandbox,
        &paths.config(),
        &crate::config::project_config(paths, cwd),
        peer_id,
        git,
    )
}

/// The tool names the system prompt uses, from those the sandbox's prose
/// uses (`tools::policy_tools`).
fn tool_names(named: &PolicyTools) -> crate::prompt::ToolNames {
    crate::prompt::ToolNames {
        shell: named.shell,
        grep: crate::tools::grep::Grep::NAME,
        skill_view: named.skill_view,
        skill_manage: named.skill_manage,
        peer: named.peer,
        edit: named.edit,
    }
}

/// The groups on before the model or a saved session asks for more. A library
/// skill turns the skills group on from the first request (ADR 0081).
pub(super) fn starting_groups(cfg: &Config, named: &PolicyTools, library_skills: bool) -> Result<BTreeSet<Group>> {
    let servers: Vec<&str> = cfg.mcp.keys().map(String::as_str).collect();
    let mut on = BTreeSet::from([Group::Core]);
    on.extend(Group::initial(&cfg.tools.initial, &servers).map_err(anyhow::Error::msg)?);
    if named.skill_view.is_some() && library_skills {
        on.insert(Group::Skills);
    }
    Ok(on)
}

/// What a new session in `cwd` would send first.
pub struct Preview {
    pub prompt: Prompt,
    /// Tool definitions as they go on the wire, without MCP servers' own.
    pub tools: Vec<Value>,
}

pub fn preview(cfg: &Config, paths: &Paths, cwd: &Path, sources: &ToolSources) -> Result<Preview> {
    let git = crate::gitstate::start(cwd);
    let memory = Store::new(paths, &cfg.memory).with_project(paths, cwd);
    let named = crate::tools::policy_tools(sources);
    let jobs = crate::jobs::Jobs::new(&cfg.jobs);
    let kit = crate::project::dir_for(paths, cwd);
    let catalog = Catalog::build_session(&cfg.tools, None, &Deck::default(), &jobs, sources, Some(&kit))?;
    let fixed = cfg.tools.fixed_surface();
    let on =
        if fixed { catalog.groups() } else { starting_groups(cfg, &named, memory.skills(paths).has_library_skills())? };
    let context = crate::context::build(&cfg.context.strategy, vec![])?;
    let tools = groups::definitions(&catalog, &on, context.tools(), fixed);
    Ok(Preview { prompt: prompt(cfg, paths, cwd, &memory, &named, None, git.wait().as_deref()), tools })
}
