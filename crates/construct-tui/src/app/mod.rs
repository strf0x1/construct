//! The TUI's top-level coordinator: wires [`Composer`], [`Transcript`], modal
//! overlays (`PromptQueue`, `Picker`, `Browser`, `Peers`), [`Turn`] and
//! [`Motion`] together, keeping all state behind narrow methods for `lib.rs`.

mod activity;
mod clip;
mod commands;
mod events;
mod input;
mod listing;
mod mouse;
pub(crate) use mouse::OFF as MOUSE_OFF;
mod rail_cmd;
mod restore;
mod splash;
mod status;
mod view;

use crate::composer::Composer;
use crate::motion::Motion;
use crate::overlays::ask::{Prompt, PromptQueue};
use crate::overlays::inspector::{
    Child as InspectorChild, Inspector, Item as InspectorItem, Kind as InspectorKind, Status as InspectorStatus,
};
use crate::overlays::peers::{Msg as PeerMsg, PeerHub, Peers};
use crate::overlays::picker::Picker;
use crate::overlays::rail::{self, Rail};
use crate::overlays::sessions::Browser;
use crate::overlays::setup::Setup;
use crate::theme;
use crate::transcript::{InspectKind, InspectStatus, Item, Transcript};
use crate::turn::Turn;
use crate::worker::SetupMsg;
use construct_core::agent::Event;
use construct_core::config::{Config, Paths};
use construct_core::skills::{Skill, Stack};
use construct_core::tools::Catalog;
use ratatui::style::Color;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

pub(crate) struct App {
    cfg: Config,
    transcript: Transcript,
    composer: Composer,
    motion: Motion,
    splash: splash::Splash,
    mouse: mouse::Mouse,
    turn: Turn,
    last_activity: Instant,
    started: Instant,
    /// The session's accounting, for the status line: summaries included,
    /// the same sums `/status` reads from the journal.
    totals: construct_core::journal::Totals,
    context_pct: u64,
    /// The session's reasoning effort, as its journal last recorded it.
    effort: construct_core::config::Effort,
    /// The session's active permission mode (`default`, `auto`, `strict`, #451).
    permission_mode: construct_core::config::PermissionMode,
    groups: Vec<String>,
    learning: Option<(String, Instant)>,
    /// Background jobs running, for the status line's count.
    jobs_running: usize,
    /// The session's jobs, so a session switch can see one still running.
    jobs: Option<construct_core::jobs::Jobs>,
    toast: Option<(String, Color, Instant)>,
    ready: bool,
    session: String,
    generation: String,
    canceller: Option<watch::Sender<bool>>,
    quit_armed: Option<Instant>,
    /// A ctrl-c sent a cancel during this turn. The agent may have finished
    /// before it looked (the reply is drawn before `TurnEnd` arrives), so a
    /// `TurnEnd` that says not interrupted takes the key as the quit arm.
    quit_on_end: bool,
    /// The session's tools, once the agent is built; display hints come from here.
    catalog: Option<Arc<Catalog>>,
    prompts: PromptQueue,
    picker: Option<Picker>,
    browser: Option<Browser>,
    inspector: Option<Inspector>,
    /// Project kit, then global library. Found on the first `/`, not at
    /// startup, so the first frame never waits on it.
    skills: Option<Stack>,
    peers: Peers,
    rail: Rail,
    /// The first-run / setup box (#516): local servers probing found, plus a
    /// line to type any other url. `None` when it is not open.
    setup: Option<Setup>,
    /// Asks the worker to (re)probe local servers; the results come back over
    /// the setup channel the UI loop reads.
    pub(crate) setup_tx: Option<mpsc::UnboundedSender<SetupMsg>>,
}

impl App {
    pub(crate) fn new(cfg: Config) -> Self {
        let permission_mode = cfg.permissions.mode;
        Self {
            transcript: Transcript::with_pictures(cfg.tui.reasoning),
            cfg,
            composer: Composer::default(),
            motion: Motion::from_env(),
            splash: splash::Splash::pick(),
            mouse: mouse::Mouse::default(),
            turn: Turn::Idle,
            last_activity: Instant::now(),
            started: Instant::now(),
            totals: Default::default(),
            context_pct: 0,
            effort: Default::default(),
            permission_mode,
            groups: vec![],
            learning: None,
            jobs_running: 0,
            jobs: None,
            toast: None,
            ready: false,
            session: String::new(),
            generation: String::new(),
            canceller: None,
            quit_armed: None,
            quit_on_end: false,
            catalog: None,
            prompts: PromptQueue::default(),
            picker: None,
            browser: None,
            inspector: None,
            skills: None,
            peers: Peers::default(),
            rail: Rail::default(),
            setup: None,
            setup_tx: None,
        }
    }

    /// Open the setup box and ask for a fresh probe of the local servers (#516).
    /// The first frame is already up; the probe fills the box when it lands.
    pub(crate) fn open_setup(&mut self) {
        self.setup = Some(Setup::open(&[], true));
        if let Some(tx) = self.setup_tx.clone() {
            tokio::spawn(async move {
                let found = construct_core::setup::probe_local().await;
                let probed: Vec<(String, String, usize)> =
                    found.iter().map(|(c, f)| (c.name.to_string(), c.url.to_string(), f.models.len())).collect();
                let _ = tx.send(SetupMsg::Probed(probed));
            });
        }
    }

    /// Background probing landed: fill the open box (or drop the result).
    pub(crate) fn on_setup_probe(&mut self, probed: &[(String, String, usize)]) {
        if let Some(s) = self.setup.as_mut() {
            s.set_probed(probed);
        }
    }

    /// A provider add finished (#516): reload the config so the box and the
    /// picker see the new provider, and say what happened.
    pub(crate) fn on_setup_result(&mut self, result: Result<(String, usize), String>) {
        match result {
            Ok((name, models)) => {
                if let Ok(paths) = construct_core::config::Paths::resolve()
                    && let Ok(mut fresh) = Config::load(&paths)
                {
                    construct_core::llm::overlay::lay_lists(&mut fresh, &paths);
                    self.cfg = fresh;
                }
                let models = if models == 1 { "1 model".to_string() } else { format!("{models} models") };
                let text = format!("added {name} · {models} · /model to switch");
                self.toast = Some((text.clone(), theme::GREEN, Instant::now()));
                self.transcript.push(Item::Notice(theme::GREEN, text));
            }
            Err(msg) => {
                self.toast = Some((msg.clone(), theme::RED, Instant::now()));
                self.transcript.push(Item::Notice(theme::RED, msg));
            }
        }
    }

    pub(crate) fn open_startup_browser(&mut self, paths: Paths, cwd: PathBuf) {
        self.browser = Some(Browser::open(paths, cwd, String::new(), true));
    }

    pub(crate) fn start_peers(&mut self, hub: Arc<dyn PeerHub>, tx: mpsc::UnboundedSender<PeerMsg>) {
        self.peers.start(hub, tx);
    }

    /// A provider's model list landed after startup: lay it under the catalog
    /// and refresh an open model picker.
    pub(crate) fn on_models_landed(&mut self, paths: &Paths) {
        construct_core::llm::overlay::lay_lists(&mut self.cfg, paths);
        if let Some(p) = self.picker.as_mut() {
            p.refresh(&self.cfg);
        }
    }

    pub(crate) fn on_turn_refused(&mut self) {
        self.turn.refused();
    }

    pub(crate) fn on_peer_msg(&mut self, msg: PeerMsg) {
        if let Some((color, text)) = self.peers.on(msg, self.catalog.as_deref()) {
            if self.peers.focused().is_some() {
                self.toast = Some((text.clone(), color, Instant::now()));
            }
            self.transcript.push(Item::Notice(color, text));
        }
    }

    pub(crate) fn on_rail_msg(&mut self, msg: rail::Msg) {
        match msg {
            rail::Msg::Watched(w) => self.rail.set_watched(w),
        }
    }

    pub(crate) fn rail_ticking(&self) -> bool {
        let ephemeral = self.catalog.as_deref().map(Catalog::wake_snapshots).unwrap_or_default();
        self.rail.ticking(&ephemeral)
    }

    pub(crate) fn push_prompt(&mut self, prompt: Prompt) {
        self.prompts.push(prompt);
    }

    pub(crate) fn on_session_event(&mut self, session: &str, ev: Event) {
        if session == self.generation {
            self.on_event(ev);
        }
    }

    pub(crate) fn paste(&mut self, s: &str) {
        let s = s.replace("\r\n", "\n").replace('\r', "\n");
        if let Some(p) = self.browser.as_mut() {
            p.paste(&s);
        } else if !self.prompts.is_empty() {
            // The prompt queue captures every key (input.rs), so a paste must
            // not fall through to the composer: a pasted sudo password would
            // otherwise sit in plain text in the input line, sendable to the
            // model (#519). The queue itself decides what a paste means.
            self.prompts.paste(&s);
        } else if let Some(ins) = self.inspector.as_mut() {
            ins.paste(&s);
        } else {
            self.composer.insert(&s);
        }
    }

    pub(super) fn open_inspector(&mut self) {
        let snap = self.transcript.inspect_snapshot();
        if snap.items.is_empty() {
            self.toast = Some(("no tool calls yet".into(), theme::DIM, Instant::now()));
            return;
        }
        let map_status = |s: InspectStatus| match s {
            InspectStatus::Running => InspectorStatus::Running,
            InspectStatus::Ok => InspectorStatus::Ok,
            InspectStatus::Err => InspectorStatus::Err,
        };
        let items = snap
            .items
            .into_iter()
            .map(|it| InspectorItem {
                block_idx: it.block_idx,
                turn: it.turn,
                wave: it.wave,
                kind: match it.kind {
                    InspectKind::Tool { name, detail, args, out, diff, children } => InspectorKind::Tool {
                        name,
                        detail,
                        args,
                        out,
                        diff,
                        children: children
                            .into_iter()
                            .map(|c| InspectorChild {
                                title: c.title,
                                detail: c.detail,
                                status: map_status(c.status),
                                ms: c.ms,
                            })
                            .collect(),
                    },
                    InspectKind::Reasoning => InspectorKind::Reasoning,
                },
                status: map_status(it.status),
                ms: it.ms,
                output: it.output,
                pinned: it.pinned,
            })
            .collect();
        self.inspector = Some(Inspector::open(items, snap.current_turn, snap.initial));
    }

    pub(crate) fn on_resize(&mut self) {
        self.transcript.clear_cache();
        self.peers.on_resize();
        self.transcript.refresh_pictures();
    }

    /// Open, narrow or close the slash palette to match the input.
    pub(crate) fn refresh_palette(&mut self) {
        let skills = &mut self.skills;
        let peers = self.peers.palette_rows();
        self.composer.refresh_palette(&self.cfg, || load_skills(skills), &peers);
    }

    pub(crate) fn animating(&self) -> bool {
        self.turn.busy()
            || self.motion.running()
            || self.browser.as_ref().is_some_and(Browser::is_loading)
            || !self.prompts.is_empty()
            || self.peers.animating()
            || self.learning.is_some()
            || self.started.elapsed() < Duration::from_millis(1600)
            || self.toast.as_ref().is_some_and(|t| t.2.elapsed() < Duration::from_secs(4))
    }

    pub(crate) fn motion_running(&self) -> bool {
        self.motion.running()
    }

    pub(crate) fn cancel(&self) {
        if let Some(c) = &self.canceller {
            c.send_replace(true);
        }
    }

    /// Every skill the user can run, read from disk now.
    fn skills(&mut self) -> Vec<Skill> {
        load_skills(&mut self.skills)
    }

    /// How full the window is, as the status line says it.
    fn context_pct_now(&self) -> u64 {
        self.totals.last_prompt * 100 / (self.cfg.context_window.max(1) as u64)
    }

    /// The first ctrl-c at an idle prompt: a second within two seconds quits.
    fn arm_quit(&mut self) {
        self.quit_armed = Some(Instant::now());
        self.toast = Some(("press ctrl+c again to quit".into(), theme::YELLOW, Instant::now()));
    }
}

fn load_skills(skills: &mut Option<Stack>) -> Vec<Skill> {
    if skills.is_none() {
        let Ok(paths) = Paths::resolve() else { return vec![] };
        let cwd = std::env::current_dir().unwrap_or_default();
        *skills = Some(Stack::new(&paths, construct_core::project::detect(&paths, &cwd).as_ref()));
    }
    skills.as_ref().map(Stack::all).unwrap_or_default()
}
