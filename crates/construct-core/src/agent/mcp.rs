//! Hot-reloading `[mcp.<name>]` entries at a turn's start (#143, ADR 0079).
//! A session reads the same layered config as startup, compares the MCP table
//! with what it last acted on, asks `Perms` before a newly added or changed
//! server may run (unless the user just approved it in an edit of the file),
//! and validates it by starting it before swapping its tools
//! into the catalog. A parse or start failure keeps the last-known-good
//! server and journals an `Event::Note`; nothing changes mid-turn. When a
//! turn-boundary reload mutates MCP tools, the cached tool surface rebuilds
//! before the next request (ADR 0104).

use super::{Agent, Event, Events};
use crate::config::{Config, McpServer, Paths};
use crate::permission::OperationAsk;
use crate::tools::Group;
use std::collections::BTreeMap;

pub(super) struct McpReload {
    /// Last global and project file bytes looked at, so unchanged files cost
    /// nothing.
    source: Option<(String, String)>,
    /// The MCP table the session last acted on, approved/denied/failed
    /// included, so an unchanged rejected or failed edit is not asked again.
    desired: BTreeMap<String, McpServer>,
    /// The session-only entries layered over the file at the last reload.
    session: BTreeMap<String, McpServer>,
    /// The last broken config text already reported, so a broken edit is
    /// surfaced once instead of every turn.
    reported: Option<String>,
}

impl McpReload {
    pub(super) fn new(cfg: &Config, paths: &Paths, cwd: &std::path::Path) -> Self {
        let read = |path: &std::path::Path| std::fs::read_to_string(path).ok();
        let global = read(&paths.config());
        let project = read(&crate::config::project_config(paths, cwd));
        Self { source: global.zip(project), desired: cfg.mcp.clone(), session: BTreeMap::new(), reported: None }
    }
}

impl Agent {
    fn note_mcp_failure(&mut self, detail: String, tx: &Events) {
        self.journal.emit(
            Event::Note {
                class: crate::mcp::NOTE_CLASS.into(),
                kind: crate::mcp::RELOAD_FAILED.into(),
                detail,
                count: 1,
            },
            tx,
        );
    }

    /// Re-read the config's MCP table at this turn's start and refresh any
    /// live server that signalled `notifications/tools/list_changed`. New or
    /// edited servers ask for approval and start once to validate before their
    /// tools join the catalog; removals drop their tools and group. Mistakes
    /// leave the previous config live and record a note.
    pub(super) async fn reload_mcp(&mut self, tx: &Events) {
        let mut changed = self.reload_mcp_config(tx).await;
        changed |= self.refresh_dirty_mcp(tx).await;
        if changed {
            self.invalidate_tool_defs();
        }
    }

    async fn refresh_dirty_mcp(&mut self, tx: &Events) -> bool {
        let mut changed = false;
        for (name, outcome) in self.mcp.refresh_dirty().await {
            match outcome {
                Ok(tools) => {
                    self.catalog.replace_mcp_tools(&name, tools);
                    changed = true;
                }
                Err(error) => self.note_mcp_failure(
                    format!("MCP server {name} failed to refresh tools after list_changed; keeping the previous tools: {error}"),
                    tx,
                ),
            }
        }
        changed
    }

    async fn reload_mcp_config(&mut self, tx: &Events) -> bool {
        let paths = [self.paths.config(), crate::config::project_config(&self.paths, self.cwd())];
        // Read both files (a missing one is empty), reporting the path that failed.
        let mut texts: Vec<String> = Vec::with_capacity(2);
        for path in &paths {
            match std::fs::read_to_string(path) {
                Ok(text) => texts.push(text),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => texts.push(String::new()),
                Err(e) => {
                    let key = format!("read:{}:{e}", path.display());
                    if self.mcp_reload.reported.as_deref() != Some(key.as_str()) {
                        self.mcp_reload.reported = Some(key);
                        self.note_mcp_failure(
                            format!(
                                "MCP config reload failed: reading {}: {e}; keeping the previous servers",
                                path.display()
                            ),
                            tx,
                        );
                    }
                    return false;
                }
            }
        }
        let source = (texts[0].clone(), texts[1].clone());
        let session = self.perms.session_mcp();
        if self.mcp_reload.source.as_ref() == Some(&source) && self.mcp_reload.session == session {
            return false;
        }
        self.mcp_reload.source = Some(source.clone());
        let key = format!("{}\u{0}{}", source.0, source.1);
        let mut desired = match Config::load_mcp_in(&self.paths, self.cwd()) {
            Ok(desired) => desired,
            Err(e) => {
                if self.mcp_reload.reported.as_deref() != Some(key.as_str()) {
                    self.mcp_reload.reported = Some(key);
                    self.note_mcp_failure(format!("MCP config reload failed: {e:#}; keeping the previous servers"), tx);
                }
                return false;
            }
        };
        for (name, cfg) in &session {
            desired.insert(name.clone(), cfg.clone());
        }
        self.mcp_reload.reported = None;
        self.mcp_reload.session = session;
        if desired == self.mcp_reload.desired {
            return false;
        }

        let mut changed = false;
        let active = self.mcp.servers();
        for name in active.keys().filter(|name| !desired.contains_key(*name)) {
            self.mcp.remove(name);
            self.catalog.remove_mcp_tools(name);
            self.groups.remove(&Group::Mcp(name.clone()));
            changed = true;
        }

        for (name, cfg) in &desired {
            let existing = self.mcp.server(name);
            if existing.as_ref() == Some(cfg) {
                continue;
            }
            let editing = existing.is_some();
            let ask = OperationAsk {
                operation: if editing { crate::mcp::RELOAD_OPERATION } else { crate::mcp::ADD_OPERATION }.into(),
                scope: name.clone(),
                detail: describe(name, cfg),
                headline: Some(if editing {
                    "Reloads an MCP server in this session with new settings and refreshes its tools:".into()
                } else {
                    "Adds an MCP server to this session and lets the model call its tools:".into()
                }),
                ..Default::default()
            };
            // An entry the user just approved in a config.toml edit is not asked again (#555);
            // a session-only answer is already live for this session (#580).
            let approved = self.perms.take_approved_mcp(name, cfg) || self.perms.session_mcp_matches(name, cfg);
            if !approved && !self.perms.operation(ask, self.ctx.cancel_signal()).await {
                continue;
            }
            let policy = crate::sandbox::Policy::for_mcp(&self.cfg.sandbox, cfg, self.ctx.cwd(), &self.paths);
            match self.mcp.install(name, cfg.clone(), policy).await {
                Ok(tools) => {
                    self.catalog.replace_mcp_tools(name, tools);
                    changed = true;
                }
                Err(error) => {
                    let detail = if editing {
                        format!("MCP server {name} failed to start; keeping the previous version: {error}")
                    } else {
                        format!("MCP server {name} failed to start: {error}")
                    };
                    self.note_mcp_failure(detail, tx);
                }
            }
        }
        self.mcp_reload.desired = desired;
        self.cfg.mcp = self.mcp.servers();
        changed
    }
}

/// The complete frozen entry the permission panel shows before approval.
fn describe(name: &str, cfg: &McpServer) -> String {
    let body = toml::to_string(cfg).unwrap_or_else(|_| format!("{cfg:#?}"));
    format!("[mcp.{name}]\n{body}")
}
