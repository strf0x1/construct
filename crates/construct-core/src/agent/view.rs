//! Narrow read-only views and session metadata operations on `Agent`. Callers
//! above the engine (TUI, ACP, CLI) inspect the session through these methods
//! instead of reaching into `Agent`'s internal fields.

use super::*;

impl Agent {
    /// A handle the UI can use to interrupt the running turn.
    pub fn canceller(&self) -> watch::Sender<bool> {
        self.cancel_tx.clone()
    }

    /// This session's durable identifier.
    pub fn session_id(&self) -> &str {
        &self.journal.session
    }

    /// All journal rows recorded for this session so far.
    pub fn entries(&self) -> Result<Vec<journal::Entry>> {
        self.journal.entries()
    }

    /// Record a human-chosen title for this session.
    pub fn rename(&self, title: &str) -> Result<()> {
        self.journal.rename(title)
    }

    /// The session's active configuration.
    pub fn config(&self) -> &Config {
        &self.cfg
    }

    /// The system prompt this session sends, in labelled sections.
    pub fn system_prompt(&self) -> Arc<crate::prompt::Prompt> {
        self.system.clone()
    }

    /// The session's tool catalog.
    pub fn catalog(&self) -> Arc<Catalog> {
        self.catalog.clone()
    }

    /// Active extra tool group labels (beyond `core` and the default everyday
    /// built-in set), for status display. The complete fixed surface has no
    /// extra-group badge.
    pub fn active_group_labels(&self) -> Vec<String> {
        if self.cfg.tools.fixed_surface() {
            return vec![];
        }
        self.groups
            .iter()
            .filter(|g| **g != Group::Core)
            .map(Group::label)
            .filter(|l| !crate::config::DEFAULT_EVERYDAY.contains(&l.as_str()))
            .collect()
    }

    /// Deck's boundary host for this session, if running in a Deck task.
    pub fn boundary(&self) -> Option<Arc<dyn crate::tools::boundary::BoundaryHost>> {
        self.boundary.clone()
    }

    /// Wire the interactive permission prompt channel (`TuiAsk`, ACP `ClientAsk`, …).
    pub fn set_permission_ask(&self, ask: Arc<dyn crate::permission::Ask>) {
        self.perms.set_ask(ask);
    }

    /// Say whether the front end draws the PNGs tool results name (the TUI on a
    /// kitty-placeholder terminal), so `read` can tell the model the user sees one.
    pub fn set_shows_images(&self, on: bool) {
        self.ctx.set_shows_images(on);
    }

    /// The session's active permission mode (`default`, `auto`, `strict`).
    pub fn permission_mode(&self) -> crate::config::PermissionMode {
        self.perms.mode()
    }

    /// Switch the session's permission mode (`/mode`, #451) and journal the change.
    pub fn set_permission_mode(&mut self, mode: crate::config::PermissionMode, tx: &Events) {
        self.perms.set_mode(mode);
        self.cfg.permissions.mode = mode;
        self.journal.emit(Event::PermissionMode { mode: mode.name().into() }, tx);
    }

    /// The session's working directory.
    pub fn cwd(&self) -> &std::path::Path {
        self.ctx.cwd()
    }

    /// The project's image blob store (ADR 0085): the bytes tool results
    /// carry, which an ACP client shows beside the calls that returned them.
    pub fn blobs(&self) -> &crate::blobs::Blobs {
        &self.blobs
    }
}
