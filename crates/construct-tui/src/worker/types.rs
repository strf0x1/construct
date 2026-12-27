//! The messages that flow between the TUI and the agent worker: the commands
//! the UI sends, what the worker reports back, and the tag that labels a
//! session's asynchronous events. Split from the task loop (issue #490).

use crate::overlays::ask::Prompt;
use construct_core::agent::{Agent, Event, Events};
use construct_core::config::Config;
use construct_core::journal::{Entry, Totals};
use construct_core::tools::ToolSources;
use std::sync::Arc;
use tokio::sync::mpsc;

/// What the setup flow tells the UI: background probing landed, or a provider
/// add finished (#516). One channel, so the UI has a single select arm.
pub(crate) enum SetupMsg {
    /// `(name, url, model_count)` for each local server probing found.
    Probed(Vec<(String, String, usize)>),
    /// A provider add finished: `Ok(name, model_count)` or `Err(message)`.
    Added(Result<(String, usize), String>),
}

pub(crate) enum Cmd {
    /// A prompt the user submitted, with any clipboard images attached
    /// (issue #490), as `(mime, bytes)`.
    Prompt {
        text: String,
        images: Vec<(String, Vec<u8>)>,
    },
    /// `/<skill> text`: run a turn with the skill loaded.
    Skill {
        name: String,
        text: String,
        original: String,
    },
    New,
    Resume(Option<String>),
    Rename(String),
    Model(String),
    Effort(construct_core::config::Effort),
    Mode(construct_core::config::PermissionMode),
    LearnNow,
    /// Add `[providers.<name>]` for `url` (#516). `name` is the probed
    /// server's own name when known, `None` for a typed url.
    AddProvider {
        url: String,
        name: Option<String>,
    },
}

pub(crate) struct Ready {
    pub(crate) session: String,
    pub(crate) tag: String,
    pub(crate) ack: Option<tokio::sync::oneshot::Sender<()>>,
    pub(crate) canceller: tokio::sync::watch::Sender<bool>,
    pub(crate) entries: Vec<Entry>,
    pub(crate) catalog: Arc<construct_core::tools::Catalog>,
    pub(crate) prompt: Arc<construct_core::prompt::Prompt>,
    pub(crate) mcp_changes: Option<tokio::sync::watch::Receiver<u64>>,
    pub(crate) spent: Totals,
    pub(crate) jobs: construct_core::jobs::Jobs,
    pub(crate) cfg: Config,
    pub(crate) groups: Vec<String>,
}

impl Ready {
    pub(crate) fn of(a: &Agent) -> anyhow::Result<Self> {
        let entries = a.entries()?;
        static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let session = a.session_id().to_string();
        let tag = format!("{session}:{}", GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let spent = Totals::of(&entries);
        let catalog = a.catalog();
        Ok(Self {
            ack: None,
            tag,
            session,
            canceller: a.canceller(),
            prompt: a.system_prompt(),
            mcp_changes: catalog.mcp_changed(),
            catalog,
            spent,
            entries,
            jobs: a.jobs(),
            cfg: a.config().clone(),
            groups: a.active_group_labels(),
        })
    }
}

pub(crate) struct Out {
    pub(crate) tx: mpsc::UnboundedSender<(String, Event)>,
    pub(crate) ready: mpsc::UnboundedSender<Ready>,
    pub(crate) prompts: mpsc::UnboundedSender<Prompt>,
    pub(crate) landed: mpsc::UnboundedSender<()>,
    /// A prompt or `/skill` command answered without a turn.
    pub(crate) refused: mpsc::UnboundedSender<()>,
    /// Setup probing and provider adds report back over this (#516).
    pub(crate) setup: mpsc::UnboundedSender<SetupMsg>,
}

pub(crate) fn session_events(id: String, out: mpsc::UnboundedSender<(String, Event)>) -> Events {
    let (tx, mut rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            let _ = out.send((id.clone(), ev));
        }
    });
    tx
}

/// How this run started: what to resume, how, and the tools the binary adds.
pub(crate) struct Launch {
    pub(crate) resume: Option<String>,
    pub(crate) startup_browser: bool,
    pub(crate) model_override: Option<String>,
    pub(crate) sources: ToolSources,
}
