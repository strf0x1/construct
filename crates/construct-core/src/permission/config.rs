//! The permission side of an agent's edit to `config.toml` (#555, ADR 0098):
//! one question showing the diff of what the edit would widen, a journal row
//! per changed setting, and what an approval means for the rest of the
//! session.
//!
//! The design choice: an approved edit is the user's answer for the entries
//! it showed, so the MCP reload that follows starts an approved server
//! without asking a second time, and approved sandbox places are reachable
//! at once, as an "always" answer to a path prompt makes them.

use super::perms::raced;
use super::{Access, OperationAsk, Perms, Request, Verdict};
use crate::config::McpServer;
use crate::event::Event;
use std::path::PathBuf;
use tokio::sync::watch;

/// The operation name an edit's question and journal rows carry.
pub const CONFIG_EDIT: &str = "config.edit";

impl Perms {
    /// Put an edit's grants to the user: `Some(Verdict::Once)` writes the
    /// file, `Some(Verdict::Session)` applies live and writes nothing, and
    /// `None` means nobody can answer. Never a rule, a mode or the classifier:
    /// only the person at the keyboard.
    pub async fn config_grant(&self, ask: OperationAsk, cancel: watch::Receiver<bool>) -> Option<Verdict> {
        let asker = self.asker();
        if !asker.interactive() {
            return None;
        }
        let ask = OperationAsk { operation: CONFIG_EDIT.into(), diff: true, ..ask };
        Some(raced(asker.ask(Request::Operation(ask)), cancel).await.verdict)
    }

    /// Journal one changed setting and what became of it.
    pub fn config_change(&self, key: &str, detail: &str, decision: &str, reason: Option<String>) {
        self.record(Event::Operation {
            operation: CONFIG_EDIT.into(),
            scope: key.into(),
            detail: detail.into(),
            decision: decision.into(),
            source: Some("config".into()),
            reason,
        });
    }

    /// The user approved `[mcp.<name>]` as `server` in an edit.
    pub fn approve_mcp(&self, name: &str, server: McpServer) {
        self.approved_mcp.lock().unwrap_or_else(|e| e.into_inner()).insert(name.into(), server);
    }

    /// Whether the user approved exactly `server` as `[mcp.<name>]` in an
    /// edit; the approval is spent by the reload that asks.
    pub fn take_approved_mcp(&self, name: &str, server: &McpServer) -> bool {
        let mut approved = self.approved_mcp.lock().unwrap_or_else(|e| e.into_inner());
        if approved.get(name) != Some(server) {
            return false;
        }
        approved.remove(name);
        true
    }

    /// Places the user approved in an edit's `[sandbox]` lists, reachable
    /// for the rest of the session as well as in the file.
    pub fn grant_config_roots(&self, access: Access, roots: Vec<PathBuf>) {
        let mut grants = self.grants();
        for root in roots {
            grants.add(access, root);
        }
    }

    /// Add `[permissions] allow` rules approved for this session, reachable
    /// now and in the file when the edit was written.
    pub fn allow_config_rules(&self, rules: &[String]) {
        let mut current = self.rules.lock().unwrap_or_else(|e| e.into_inner());
        for raw in rules {
            current.add_allow(raw);
        }
    }

    /// An `[mcp.<name>]` entry the user allowed for this session only.
    pub fn remember_session_mcp(&self, name: &str, server: McpServer) {
        self.session_mcp.lock().unwrap_or_else(|e| e.into_inner()).insert(name.into(), server);
    }

    /// Drop a session-only MCP entry, when a written edit supersedes it.
    pub fn forget_session_mcp(&self, name: &str) {
        self.session_mcp.lock().unwrap_or_else(|e| e.into_inner()).remove(name);
    }

    /// The MCP entries allowed for this session only, for the turn's reload.
    pub fn session_mcp(&self) -> std::collections::BTreeMap<String, McpServer> {
        self.session_mcp.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Whether `server` is the MCP entry the user allowed for this session.
    pub fn session_mcp_matches(&self, name: &str, server: &McpServer) -> bool {
        self.session_mcp.lock().unwrap_or_else(|e| e.into_inner()).get(name) == Some(server)
    }
}
