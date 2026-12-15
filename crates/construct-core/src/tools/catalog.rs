//! The session's tool catalog: registration, groups and dispatch.
//! A disabled tool is absent from every lookup, including lazy MCP discovery.

mod front;

use super::live::{LiveTools, Note};
use super::{Call, Ctx, Deck, Display, ENABLE_TOOLS, Group, Output, Tool, ToolError, ToolKind, ToolSources, builtin};
use crate::config::ToolsConfig;
use anyhow::{Result, bail};
use serde_json::Value;
use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex, RwLock};

/// The tools this session has. Definition order in requests is the order
/// tools are pushed in `build` (then MCP tools in discovery order), grouped
/// by `Group`'s order.
pub struct Catalog {
    /// Grows when an MCP server starts (`start_mcp`); a live source's tools
    /// are swapped at a turn's start (`refresh_live`).
    tools: RwLock<Vec<Arc<dyn Tool>>>,
    mcp: Option<Arc<crate::mcp::Manager>>,
    /// Names removed by `[tools] disabled`, kept to filter MCP tools, which
    /// are only known once their server starts.
    disabled: Vec<String>,
    /// Sources whose tools change while the session runs, and the names each
    /// has in `tools` now.
    live: Vec<Live>,
    /// Notes from loading the live tools when the catalog was built, for the
    /// first `refresh_live` to hand the session.
    pending: Mutex<Vec<Note>>,
}

/// A live source and the names its tools have in the catalog now.
type Live = (Arc<dyn LiveTools>, Mutex<Vec<String>>);

impl Catalog {
    /// The one place implementations are chosen.
    pub fn build(cfg: &ToolsConfig, mcp: Option<Arc<crate::mcp::Manager>>) -> Result<Catalog> {
        Self::build_with(cfg, mcp, &Deck::default())
    }

    /// `build` for a process Deck runs, with the surfaces it gave this task.
    pub fn build_with(cfg: &ToolsConfig, mcp: Option<Arc<crate::mcp::Manager>>, deck: &Deck) -> Result<Catalog> {
        Self::build_extended(cfg, mcp, deck, &ToolSources::default())
    }

    /// `build_with` plus the tools the composition root's `sources` add.
    pub fn build_extended(
        cfg: &ToolsConfig,
        mcp: Option<Arc<crate::mcp::Manager>>,
        deck: &Deck,
        sources: &ToolSources,
    ) -> Result<Catalog> {
        let jobs = crate::jobs::Jobs::new(&Default::default());
        Self::build_session(cfg, mcp, deck, &jobs, sources, None)
    }

    /// `build_extended` bound to a live session's background job registry
    /// and its project kit (`kit`, for live sources such as a project's
    /// approved tool scripts).
    pub fn build_session(
        cfg: &ToolsConfig,
        mcp: Option<Arc<crate::mcp::Manager>>,
        deck: &Deck,
        jobs: &crate::jobs::Jobs,
        sources: &ToolSources,
        kit: Option<&std::path::Path>,
    ) -> Result<Catalog> {
        let mut tools = builtin::core_tools(cfg, deck, sources, jobs)?;
        tools.extend(sources.tools(cfg, deck, jobs)?);
        let mut seen = HashSet::new();
        if let Some(t) = tools.iter().find(|t| !seen.insert(t.name().to_string())) {
            bail!("tools.search_name: {:?} is already a tool", t.name());
        }
        // An old name in `disabled` still disables the tool it became.
        let disabled: Vec<String> = cfg
            .disabled
            .iter()
            .map(|d| if tools.iter().any(|t| t.name() == d) { d.as_str() } else { builtin::canonical(d) }.to_string())
            .collect();
        for d in &disabled {
            if crate::mcp::server_of(d).is_none() && !tools.iter().any(|t| t.name() == d) {
                bail!("tools.disabled: unknown tool {d:?}");
            }
        }
        tools.retain(|t| !disabled.iter().any(|d| d == t.name()));
        let live = sources.live(cfg, kit).into_iter().map(|l| (l, Mutex::new(Vec::new()))).collect();
        let c = Catalog { tools: RwLock::new(tools), mcp, disabled, live, pending: Mutex::new(Vec::new()) };
        let notes = c.reload_live();
        c.pending.lock().unwrap_or_else(|e| e.into_inner()).extend(notes);
        Ok(c)
    }

    /// Ask the live sources for their tools again, at a turn's start: a
    /// source whose set changed has its old tools replaced. A live tool
    /// named like one the catalog already has, or disabled, is left out.
    /// Returns what to journal as notes.
    pub fn refresh_live(&self) -> Vec<Note> {
        let mut notes = std::mem::take(&mut *self.pending.lock().unwrap_or_else(|e| e.into_inner()));
        notes.extend(self.reload_live());
        notes
    }

    fn reload_live(&self) -> Vec<Note> {
        let mut notes = Vec::new();
        for (source, names) in &self.live {
            let found = source.refresh();
            notes.extend(found.notes);
            let Some(set) = found.tools else { continue };
            let mut names = names.lock().unwrap_or_else(|e| e.into_inner());
            #[expect(clippy::unwrap_used, reason = "poisoned lock: a panic elsewhere")]
            let mut tools = self.tools.write().unwrap();
            tools.retain(|t| !names.iter().any(|n| n == t.name()));
            names.clear();
            for t in set {
                let name = t.name().to_string();
                if self.disabled.contains(&name) {
                    continue;
                }
                if tools.iter().any(|x| x.name() == name) {
                    let detail = format!("{name} is already a tool; the live one is left out");
                    notes.push(Note { class: "tools".into(), kind: "name_clash".into(), detail });
                    continue;
                }
                names.push(name);
                tools.push(t);
            }
        }
        notes
    }

    /// Retry starting an MCP server if needed and add the tools it lists, minus
    /// `[tools] disabled`. Calling it again for a started server adds nothing.
    pub async fn start_mcp(&self, server: &str) -> Result<()> {
        let Some(m) = &self.mcp else { bail!("no MCP server {server}") };
        let listed = m.ensure(server).await?;
        #[expect(clippy::unwrap_used, reason = "poisoned lock: a panic elsewhere")]
        let mut tools = self.tools.write().unwrap();
        for t in listed {
            let t = builtin::mcp::McpTool::new(m, server, t);
            if !self.disabled.iter().any(|d| d == t.name()) && !tools.iter().any(|x| x.name() == t.name()) {
                tools.push(Arc::new(t));
            }
        }
        Ok(())
    }

    #[expect(clippy::unwrap_used, reason = "poisoned lock: a panic elsewhere")]
    fn tools(&self) -> std::sync::RwLockReadGuard<'_, Vec<Arc<dyn Tool>>> {
        self.tools.read().unwrap()
    }

    /// The tool called `name`, or the one it was renamed to: a model that
    /// learned the old name, or an old journal replayed, still reaches it.
    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        let tools = self.tools();
        let find = |n: &str| tools.iter().find(|t| t.name() == n).cloned();
        find(name).or_else(|| find(builtin::canonical(name)))
    }

    /// The kind of the named tool; `other` for one the catalog doesn't have.
    pub fn kind_of(&self, name: &str) -> ToolKind {
        self.get(name).map(|t| t.kind()).unwrap_or_default()
    }

    pub fn names(&self) -> Vec<String> {
        self.tools().iter().map(|t| t.name().to_string()).collect()
    }

    /// The groups this catalog has a tool in, MCP servers' only once
    /// started: what `enable_tools` may offer (#271).
    pub fn groups(&self) -> BTreeSet<Group> {
        self.tools().iter().map(|t| t.group()).collect()
    }

    /// Every configured MCP server and its current state; never blocks.
    pub fn mcp_status(&self) -> Vec<crate::mcp::McpSnapshot> {
        self.mcp.as_ref().map(|m| m.statuses()).unwrap_or_default()
    }

    /// A signal that changes when an MCP server's status changes.
    pub fn mcp_changed(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        self.mcp.as_ref().map(|m| m.changed())
    }

    /// Ephemeral wakes set by tools in this catalog (the `wake` tool's live registry).
    pub fn wake_snapshots(&self) -> Vec<crate::wake::WakeSnapshot> {
        let mut out = Vec::new();
        for t in self.tools().iter() {
            if let Some(s) = t.wake_status() {
                out.extend(s.snapshots());
            }
        }
        out
    }

    /// Tool definitions for the enabled groups, in a stable order.
    pub fn definitions<'a>(&self, enabled: impl IntoIterator<Item = &'a Group>) -> Vec<Value> {
        let enabled: BTreeSet<&Group> = enabled.into_iter().collect();
        let tools = self.tools();
        let mut out = Vec::new();
        for g in enabled {
            out.extend(tools.iter().filter(|t| t.group() == *g).map(|t| t.definition()));
        }
        out
    }

    /// The group that owns `name`, so a call to a tool the model wasn't shown
    /// can switch its group on. None for anything not in the catalog.
    pub fn group_of(&self, name: &str) -> Option<Group> {
        if let Some(t) = self.get(name) {
            return Some(t.group());
        }
        if self.disabled.iter().any(|d| d == name || d == builtin::canonical(name)) {
            return None;
        }
        // A server's tools join the catalog when it starts; naming one of
        // them is how the model asks for that.
        Some(Group::Mcp(crate::mcp::server_of(name)?.to_string()))
    }

    pub fn readonly(&self, name: &str) -> bool {
        self.get(name).is_some_and(|t| t.readonly())
    }

    pub fn display(&self, name: &str) -> Display {
        match self.get(name) {
            Some(t) => t.display(),
            None if name == ENABLE_TOOLS => Display { primary_arg: "groups", ..Display::default() },
            None => Display::default(),
        }
    }

    /// Groups not yet on, with a short description for `enable_tools`.
    pub fn offerable(&self, enabled: &BTreeSet<Group>) -> Vec<(Group, String)> {
        let mut out = vec![];
        let base = [
            (Group::Web, ""),
            (
                Group::Developer,
                "approved host-authenticated GitHub issues, git commits, pushes and pull requests; git status and staging in a linked worktree",
            ),
            (Group::Peers, "send work to peer constructs on other machines and check on it"),
            (Group::Wakes, "be woken later by a timer, a command, a file change or a log line"),
            (Group::Scripts, ""),
            (Group::Memory, "durable memory of the user and machine"),
            (Group::History, "search past sessions"),
            (Group::Skills, "load saved procedures"),
            (Group::SkillWrite, "write the skill library"),
        ];
        for (g, d) in base {
            let names: Vec<String> =
                self.tools().iter().filter(|t| t.group() == g).map(|t| t.name().to_string()).collect();
            if names.is_empty() || enabled.contains(&g) {
                continue;
            }
            // The web pair and the scripts are described by their tools' names.
            let d = match (g == Group::Scripts, d.is_empty()) {
                (true, _) => format!("write and run JS tools: {}", names.join(", ")),
                (false, true) => names.join(", "),
                (false, false) => d.to_string(),
            };
            out.push((g, d));
        }
        if let Some(m) = &self.mcp {
            for (name, s) in m.servers() {
                let g = Group::Mcp(name.clone());
                if !enabled.contains(&g) {
                    out.push((g, crate::text::truncate(&s.description, 80)));
                }
            }
        }
        out
    }

    /// Run a call by name. Unknown and disabled tools are both "unknown tool".
    pub async fn call(&self, ctx: &Ctx, name: &str, args: &str) -> Result<Output, ToolError> {
        self.call_with(ctx, &Call::detached(""), name, args).await
    }

    /// `call` for a call the agent is running: `call` carries its id and the
    /// session's event stream.
    pub async fn call_with(&self, ctx: &Ctx, call: &Call, name: &str, args: &str) -> Result<Output, ToolError> {
        let (a, repaired) = super::repair::parse_args(args)
            .map_err(|e| ToolError::new("bad_json", format!("arguments are not valid JSON ({e}); resend the call")))?;
        if let Some(kind) = repaired {
            call.emit(crate::event::Event::Note {
                class: "tools".into(),
                kind: "args_repaired".into(),
                detail: format!("{name}: {}", kind.as_str()),
                count: 1,
            });
        }
        if let Some(t) = self.get(name) {
            return ctx.redact_call_result(name, call, t.call_with(ctx, call, a).await);
        }
        Err(ToolError::new("unknown_tool", format!("unknown tool {name}")))
    }
}
