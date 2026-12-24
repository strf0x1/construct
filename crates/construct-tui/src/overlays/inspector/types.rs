//! Plain data types for the Tool Inspector overlay: kept free of `transcript`
//! so `overlays` keeps its one-way architecture boundary (`docs/architecture.toml`).

use construct_core::tools::OutputKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Status {
    Running,
    Ok,
    Exit(i32),
    Err,
}

#[derive(Debug, Clone)]
pub(crate) struct Child {
    pub(crate) title: String,
    pub(crate) detail: String,
    pub(crate) status: Status,
    pub(crate) ms: u64,
}

#[derive(Debug, Clone)]
pub(crate) enum Kind {
    Tool {
        name: String,
        detail: String,
        args: String,
        out: OutputKind,
        diff: Option<(usize, usize)>,
        children: Vec<Child>,
    },
    Reasoning,
}

#[derive(Debug, Clone)]
pub(crate) struct Item {
    pub(crate) block_idx: usize,
    pub(crate) turn: usize,
    pub(crate) wave: usize,
    pub(crate) kind: Kind,
    pub(crate) status: Status,
    pub(crate) ms: u64,
    pub(crate) output: String,
    pub(crate) pinned: bool,
}

impl Item {
    pub(super) fn title(&self) -> &str {
        match &self.kind {
            Kind::Tool { name, .. } => name,
            Kind::Reasoning => "thought",
        }
    }

    pub(super) fn detail(&self) -> String {
        match &self.kind {
            Kind::Tool { detail, .. } => detail.clone(),
            Kind::Reasoning => {
                let first = self.output.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
                construct_core::text::truncate(first, 80)
            }
        }
    }

    pub(super) fn is_reasoning(&self) -> bool {
        matches!(self.kind, Kind::Reasoning)
    }

    pub(super) fn pretty_args(&self) -> String {
        match &self.kind {
            Kind::Tool { args, .. } => {
                if args.trim().is_empty() {
                    return "(no arguments)".into();
                }
                serde_json::from_str::<serde_json::Value>(args)
                    .and_then(|v| serde_json::to_string_pretty(&v))
                    .unwrap_or_else(|_| args.clone())
            }
            Kind::Reasoning => "(reasoning block has no arguments)".into(),
        }
    }

    pub(super) fn matches(&self, needle: &str) -> bool {
        if needle.is_empty() {
            return true;
        }
        if self.title().to_lowercase().contains(needle) || self.output.to_lowercase().contains(needle) {
            return true;
        }
        match &self.kind {
            Kind::Tool { detail, args, children, .. } => {
                detail.to_lowercase().contains(needle)
                    || args.to_lowercase().contains(needle)
                    || children
                        .iter()
                        .any(|c| c.title.to_lowercase().contains(needle) || c.detail.to_lowercase().contains(needle))
            }
            Kind::Reasoning => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    Turn,
    Session,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pane {
    List,
    Output,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Stay,
    Close,
    /// Toggle pinning this transcript block expanded inline and close.
    Pin(usize),
    /// Copy this text to the clipboard (overlay stays open).
    Copy(String),
}
