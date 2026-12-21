//! Hot-reloading `[mcp.<name>]` entries at a turn's start (#143, ADR 0079).
//! A session reads the same layered config as startup, compares the MCP table
//! with what it last acted on, asks `Perms` before a newly added or changed
//! server may run (unless the user just approved it in an edit of the file),
//! and validates it by starting it before swapping its tools
//! into the catalog. A parse or start failure keeps the last-known-good
//! server and journals an `Event::Note`; nothing changes mid-turn.

use super::{Agent, Event, Events};
use crate::config::{Config, McpServer, Paths};
use crate::permission::OperationAsk;
use crate::tools::Group;
use std::collections::BTreeMap;

pub(super) struct McpReload {
    /// Last config-file bytes looked at, so an unchanged file costs nothing.
    source: Option<String>,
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
    pub(super) fn new(cfg: &Config, paths: &Paths) -> Self {
        Self {
            source: std::fs::read_to_string(paths.config()).ok(),
            desired: cfg.mcp.clone(),
            session: BTreeMap::new(),
            reported: None,
        }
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

    /// Re-read the config's MCP table at this turn's start. New or edited
    /// servers ask for approval and start once to validate before their tools
    /// join the catalog; removals drop their tools and group. Mistakes leave
    /// the previous config live and record a note.
    pub(super) async fn reload_mcp(&mut self, tx: &Events) {
        let path = self.paths.config();
        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => {
                let key = format!("read: {e}");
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
                return;
            }
        };
        let session = self.perms.session_mcp();
        if self.mcp_reload.source.as_deref() == Some(raw.as_str()) && self.mcp_reload.session == session {
            return;
        }
        self.mcp_reload.source = Some(raw.clone());
        let mut desired = match Config::load_mcp(&self.paths) {
            Ok(desired) => desired,
            Err(e) => {
                if self.mcp_reload.reported.as_deref() != Some(raw.as_str()) {
                    self.mcp_reload.reported = Some(raw);
                    self.note_mcp_failure(format!("MCP config reload failed: {e:#}; keeping the previous servers"), tx);
                }
                return;
            }
        };
        for (name, cfg) in &session {
            desired.insert(name.clone(), cfg.clone());
        }
        self.mcp_reload.reported = None;
        self.mcp_reload.session = session;
        if desired == self.mcp_reload.desired {
            return;
        }

        let active = self.mcp.servers();
        for name in active.keys().filter(|name| !desired.contains_key(*name)) {
            self.mcp.remove(name);
            self.catalog.remove_mcp_tools(name);
            self.groups.remove(&Group::Mcp(name.clone()));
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
                Ok(tools) => self.catalog.replace_mcp_tools(name, tools),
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
    }
}

/// The complete frozen entry the permission panel shows before approval.
fn describe(name: &str, cfg: &McpServer) -> String {
    let body = toml::to_string(cfg).unwrap_or_else(|_| format!("{cfg:#?}"));
    format!("[mcp.{name}]\n{body}")
}
