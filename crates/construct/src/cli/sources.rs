//! The tools this binary adds to every session beyond the engine's own.
//!
//! The design choice: this is the composition root's one place to register
//! them (#314). Core only offers `ToolSource`; which crates plug in is decided
//! here. Each source sits behind a cargo feature of the binary (ADR 0064), and
//! that `cfg` is the only one a tool crate costs.

use construct_core::tools::ToolSources;
use construct_core::wake::WakeSources;

/// The operator's scripts, when this build has them: one instance each,
/// shared by the wake bus's filter, the sessions' tool source and, in
/// `construct peer`, the hub's `construct hub script` requests (#421, #548),
/// so a push is live in the next event or turn.
#[derive(Clone, Default)]
pub(super) struct Scripts {
    #[cfg(feature = "script")]
    pub(super) wake: Option<construct_script::WakeScripts>,
    #[cfg(feature = "script")]
    pub(super) tools: Option<construct_script::ToolScripts>,
}

impl Scripts {
    pub(super) fn for_home(cfg: &construct_core::config::Config) -> Self {
        #[cfg(feature = "script")]
        return match construct_core::config::Paths::resolve() {
            Ok(p) => Self {
                wake: Some(construct_script::WakeScripts::for_home(&p, &cfg.script)),
                tools: Some(construct_script::ToolScripts::for_home(&p, &cfg.script)),
            },
            Err(_) => Self::default(),
        };
        #[cfg(not(feature = "script"))]
        {
            let _ = cfg;
            Self::default()
        }
    }

    /// Give the wake scripts read-only `ctx.tools` (#435), run in `cwd` (the
    /// process's own, which a filter decides in before any lane exists)
    /// under `cfg`'s sandbox. Called once the subcommand has resolved it.
    pub(super) fn attach_tools(&self, cfg: &construct_core::config::Config, cwd: &std::path::Path) {
        #[cfg(feature = "script")]
        if let (Some(w), Ok(paths)) = (&self.wake, construct_core::config::Paths::resolve()) {
            match construct_script::WakeTools::new(cfg, &paths, cwd.to_path_buf()) {
                Ok(tools) => w.set_tools(tools),
                Err(e) => eprintln!("construct: wake scripts get no tools: {e:#}"),
            }
        }
        #[cfg(not(feature = "script"))]
        let _ = (cfg, cwd);
    }

    /// Load the kit's approved wake scripts for this process's project
    /// (#436): `watch` and `peer` run with `cwd` as the project, so the
    /// filters a session in it proposed run unattended on its events.
    pub(super) fn attach_project(&self, paths: &construct_core::config::Paths, cwd: &std::path::Path) {
        #[cfg(feature = "script")]
        if let Some(w) = &self.wake {
            w.add_project(construct_core::project::dir_for(paths, cwd));
        }
        #[cfg(not(feature = "script"))]
        let _ = (paths, cwd);
    }
}

/// Wake sources and filters this binary composes for `construct watch` and
/// `construct peer` (ADR 0079). Feature-gated sources and script filters plug
/// in here alongside `tool_sources`.
pub(super) fn wake_sources(scripts: &Scripts) -> WakeSources {
    let sources = WakeSources::builtin();
    // `file` and `log` triggers (#419).
    #[cfg(feature = "wakes")]
    let sources = sources.with_source(construct_wakes::FileSource).with_source(construct_wakes::LogSource);
    // Operator wake scripts in `$CONSTRUCT_HOME/scripts/wakes/`, after the
    // declarative `match` filter (#417).
    #[cfg(feature = "script")]
    let sources = match &scripts.wake {
        Some(w) => sources.with_filter(w.clone()),
        None => sources,
    };
    #[cfg(not(feature = "script"))]
    let _ = scripts;
    sources
}

/// In the order the tools were pushed when they lived in core, so the
/// manifest's list reads as it did.
pub(super) fn tool_sources(cfg: &construct_core::config::Config, scripts: Option<&Scripts>) -> ToolSources {
    #[cfg(not(feature = "script"))]
    let _ = (cfg, scripts);
    let sources = ToolSources::default();
    #[cfg(feature = "web")]
    let sources = sources.with(construct_tools_web::Web);
    #[cfg(feature = "memory")]
    let sources = sources.with(construct_tools_memory::MemoryTools);
    #[cfg(feature = "skills")]
    let sources = sources.with(construct_tools_skills::Skills);
    #[cfg(feature = "history")]
    let sources = sources.with(construct_tools_history::History);
    #[cfg(feature = "jobs")]
    let sources = sources.with(construct_tools_jobs::Jobs);
    // Wakes the agent sets, run by the same sources as `[[wakes]]` (#421);
    // operator scripts filter the bus, never an agent's own wake.
    #[cfg(feature = "wake-tool")]
    let sources = sources.with(construct_tools_wake::WakeTools(wake_sources(&Scripts::default())));
    #[cfg(feature = "deck")]
    let sources = sources.with(construct_deck::DeckTools);
    // The operator's tool scripts in `$CONSTRUCT_HOME/scripts/tools/`,
    // reloaded at each turn's start (#417). A caller that already made one
    // (watch, peer) passes its shared instance so hub pushes land there.
    #[cfg(feature = "script")]
    let tool_scripts = scripts.and_then(|s| s.tools.clone()).or_else(|| {
        construct_core::config::Paths::resolve()
            .ok()
            .map(|paths| construct_script::ToolScripts::for_home(&paths, &cfg.script))
    });
    #[cfg(feature = "script")]
    let sources = match tool_scripts {
        Some(t) => sources.with(t),
        None => sources,
    };
    // The `peer` tool talks to this home's hub; it exists only once there is one.
    #[cfg(feature = "hub")]
    let sources = match construct_core::config::Paths::resolve() {
        Ok(paths) => {
            sources.with(construct_tools_peers::Peers(std::sync::Arc::new(super::hub::tool::Socket::new(&paths))))
        }
        Err(_) => sources,
    };
    sources.with_features(super::features::FEATURES)
}

/// The TUI's way to the hub's peers, when this build has a hub (#365).
pub(super) fn peer_hub(paths: &construct_core::config::Paths) -> Option<std::sync::Arc<dyn construct_tui::PeerHub>> {
    #[cfg(feature = "hub")]
    return Some(std::sync::Arc::new(super::hub::tui::Socket::new(paths)));
    #[cfg(not(feature = "hub"))]
    {
        let _ = paths;
        None
    }
}
