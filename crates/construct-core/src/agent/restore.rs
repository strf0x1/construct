//! Build fresh runtime state around the selected journal. Saved context and
//! accounting survive; permissions, processes and cancellation handles do not.

use super::*;
use crate::event::SessionOrigin;

/// Optional session-creation overrides: resume id, model override, wake origin,
/// and per-session learning override (ADR 0079).
#[derive(Clone, Default)]
pub struct Options {
    pub resume: Option<String>,
    pub model_override: Option<String>,
    pub origin: Option<SessionOrigin>,
    /// When `Some(false)`, disables background learning for this session even
    /// if `[learn] enabled = true` globally.
    pub learn: Option<bool>,
    /// Peer id when running under `construct peer`, so the agent knows which
    /// host it represents on the hub.
    pub peer_id: Option<String>,
}

impl Agent {
    pub fn new(cfg: Config, paths: Paths, cwd: std::path::PathBuf, resume: Option<String>) -> Result<Self> {
        Self::build(cfg, paths, cwd, &ToolSources::default(), Options { resume, ..Default::default() })
    }

    /// An explicit launch or recovery model choice wins over saved policy.
    pub fn new_with_model(
        cfg: Config,
        paths: Paths,
        cwd: std::path::PathBuf,
        resume: Option<String>,
        model_override: Option<&str>,
    ) -> Result<Self> {
        Self::new_with_tools(cfg, paths, cwd, resume, model_override, &ToolSources::default())
    }

    /// `new_with_model` for a process whose composition root adds tools
    /// (`ToolSources`), such as the Deck ones.
    pub fn new_with_tools(
        cfg: Config,
        paths: Paths,
        cwd: std::path::PathBuf,
        resume: Option<String>,
        model_override: Option<&str>,
        sources: &ToolSources,
    ) -> Result<Self> {
        Self::build(
            cfg,
            paths,
            cwd,
            sources,
            Options { resume, model_override: model_override.map(str::to_string), ..Default::default() },
        )
    }

    /// Build a session with explicit `Options` (such as a wake `SessionOrigin`
    /// or per-trigger learning opt-out).
    pub fn new_with_options(
        cfg: Config,
        paths: Paths,
        cwd: std::path::PathBuf,
        sources: &ToolSources,
        opts: Options,
    ) -> Result<Self> {
        Self::build(cfg, paths, cwd, sources, opts)
    }

    fn build(
        mut cfg: Config,
        paths: Paths,
        cwd: std::path::PathBuf,
        sources: &ToolSources,
        opts: Options,
    ) -> Result<Self> {
        let Options { resume, model_override, origin, learn: learn_override, peer_id } = opts;
        if let Some(enabled) = learn_override {
            cfg.learn.enabled = cfg.learn.enabled && enabled;
        }
        let model_override = model_override.as_deref();
        let file = journal::path(&paths, &cwd);
        if let Some(choice) = model_override {
            cfg.select_model(choice)?;
        }
        let mut effort = crate::config::Effort::Default;
        if let Some(id) = &resume {
            // Validate before credentials, side effects or recovery repairs.
            let local = file.exists() && journal::Journal::read_only(&file)?.last_seq(id)? > 0;
            let source = if local { file.clone() } else { journal::find(&paths, id)?.0 };
            let entries = journal::Journal::read_only(&source)?.strict(id)?;
            journal::validate_directory(&entries, &cwd)?;
            crate::context::check_resume(
                crate::context::strategy_of(entries.iter().map(|e| &e.event)),
                &cfg.context.strategy,
            )?;
            if model_override.is_none()
                && let Some((model, provider)) = journal::saved_model(&entries)
            {
                cfg.select_saved_model(&model, provider.as_deref())?;
            }
            effort = journal::saved_effort(&entries);
        }
        limits::check_window(&cfg.context.strategy, u64::from(cfg.context_window), &cfg.model)?;
        let git = crate::gitstate::start(&cwd); // a process (#497): overlaps setup, collected at the prompt
        let ep = cfg.endpoint();
        let client = llm::Client::new(&ep, ep.require(ep.key())?)?;
        let memory = crate::memory::Store::new(&paths, &cfg.memory).with_project(&paths, &cwd);
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let mcp = Arc::new(crate::mcp::Manager::new(cfg.mcp.clone(), &cfg.sandbox, &cwd, &paths));
        let redactor = Arc::new(crate::guard::Redactor::for_workspace(cwd.clone()));
        let jobs = crate::jobs::Jobs::new_with_redactor(&cfg.jobs, Some(redactor.clone()));
        let wakes = crate::wake::Inbox::default();
        if let Some(id) = &resume {
            let saved = journal::Journal::open(&file)?.since(id, 0)?;
            jobs.resume(&saved.iter().map(|e| e.event.clone()).collect::<Vec<_>>());
            let ttl_ms = cfg.wake.default_ttl_duration().map(|d| d.as_millis() as u64).unwrap_or(900_000);
            let pairs: Vec<(u64, &Event)> = saved.iter().map(|e| (e.at_ms, &e.event)).collect();
            wakes.resume(crate::wake::unconsumed(&pairs, crate::wake::now_ms(), ttl_ms));
        }
        let boundary = cfg.deck.as_ref().and_then(|deck| sources.boundary(&deck.boundary_url));
        let deck = crate::tools::Deck {
            boundary: boundary.clone(),
            github: cfg.github_gateway.clone(),
            control: crate::config::deck::control_url(),
        };
        let kit = crate::project::dir_for(&paths, &cwd);
        let catalog =
            Arc::new(Catalog::build_session(&cfg.tools, Some(mcp.clone()), &deck, &jobs, sources, Some(&kit))?);
        let mcp_reload = mcp::McpReload::new(&cfg, &paths);
        let manifest = Manifest::new(&cfg, catalog.names());
        let cwd_s = cwd.display().to_string();
        let mut unsent = vec![];
        let resume_id = resume.clone();
        let (writer, mut context) = match resume {
            Some(id) => journal::Writer::resume(&file, &id)?,
            None => {
                let (w, head) = journal::Writer::create(&file, |id| Event::Head {
                    id,
                    harness: "construct".into(),
                    version: env!("CARGO_PKG_VERSION").into(),
                    cwd: cwd_s.clone(),
                    model: cfg.model.clone(),
                    manifest: manifest.clone(),
                    parent_session: None,
                    parent_call_id: None,
                    origin: origin.map(Box::new),
                })?;
                unsent.push(head);
                (w, crate::context::build(&cfg.context.strategy, vec![])?)
            }
        };
        let named = crate::tools::policy_tools(sources);
        let system = crate::prompt::build(
            &cwd,
            &memory,
            &memory.skills(&paths),
            &cfg.learn.strategy,
            crate::prompt::ToolNames {
                shell: named.shell,
                grep: crate::tools::grep::Grep::NAME,
                skill_view: named.skill_view,
                skill_manage: named.skill_manage,
                peer: named.peer,
            },
            cfg.tools.search_tool(),
            &cfg.sandbox,
            peer_id.as_deref(),
            git.wait().as_deref(),
        );
        let sandbox = crate::sandbox::Policy::new(&cfg.sandbox, &cwd, &paths);
        let prompt = Message::system(system);
        let system_recorded = context.set_system(prompt.clone());
        let perms = Arc::new(
            crate::permission::Perms::for_session(&paths, sandbox, named, &cfg.permissions, &cfg.jev)
                .with_operation_grants(&cfg.github.allow),
        );
        let github = Arc::new(crate::github::Session::new(&cfg.github, &cwd, deck.github.is_some()));
        let ctx = Arc::new(
            Ctx::with_perms(cwd, paths.clone(), memory, cancel_rx, perms.clone())
                .with_redactor(redactor)
                .with_github(github),
        );
        let entries = writer.entries()?;
        let bytes_per_token = learned_ratio(&entries).unwrap_or(4.0);
        let totals = journal::Totals::of(&entries);
        let mut groups = BTreeSet::new();
        groups.insert(Group::Core);
        let servers: Vec<&str> = cfg.mcp.keys().map(String::as_str).collect();
        groups.extend(Group::initial(&cfg.tools.initial, &servers).map_err(anyhow::Error::msg)?);
        if boundary.is_some() {
            groups.insert(Group::Boundary);
        }
        if deck.control.is_some() {
            groups.insert(Group::Coordinator);
        }
        // The system prompt indexes every skill (kit and global), so the tool
        // that loads them is on whenever one exists (ADR 0081).
        if named.skill_view.is_some() && !ctx.skills().all().is_empty() {
            groups.insert(Group::Skills);
        }
        for e in &entries {
            match &e.event {
                Event::Route { groups: saved, .. } => groups.extend(saved.iter().filter_map(|g| Group::parse(g))),
                Event::Request { tools, .. } => groups.extend(tools.iter().filter_map(|name| catalog.group_of(name))),
                // A request names only what the model was shown; under a
                // fronting tool (code mode's `only`) that hides the groups
                // the model switched on.
                Event::ToolStart { name, args, .. } if name == ENABLE_TOOLS => {
                    let v: serde_json::Value = serde_json::from_str(args).unwrap_or_default();
                    let named = v["groups"].as_array().into_iter().flatten().filter_map(serde_json::Value::as_str);
                    groups.extend(named.filter_map(Group::parse));
                }
                _ => {}
            }
        }
        groups.retain(|g| !matches!(g, Group::Mcp(name) if !cfg.mcp.contains_key(name)));
        if !system_recorded {
            let ev = Event::for_message(prompt);
            writer.record(&ev);
            unsent.push(ev);
        }
        if let Some(entry) =
            entries.iter().rev().find(|e| matches!(e.event, Event::Recovered { .. } | Event::TurnEnd { .. }))
            && matches!(entry.event, Event::Recovered { .. })
        {
            unsent.push(entry.event.clone());
        }
        if resume_id.is_some() && model_override.is_some() {
            writer.record(&Event::Model(crate::event::payload::ModelSwitch {
                model: cfg.model.clone(),
                provider: cfg.provider_name(),
                context_window: cfg.context_window,
                max_tokens: cfg.max_tokens,
                effort,
            }));
        }
        if let Some(message) = writer.take_failure() {
            unsent.push(Event::Error { message });
        }
        let learn = learn::Progress::new(
            journal::prompts(&entries).len() as u32,
            entries.iter().filter(|e| matches!(e.event, Event::ToolStart { .. })).count() as u32,
            context.log().len(),
            writer.last_seq(),
        );
        // Issue #490: reclaim image blobs no session references. Off the first
        // frame and best-effort, so a session starts even when the sweep cannot
        // run.
        spawn_blob_sweep(paths.clone(), ctx.cwd().to_path_buf());
        Ok(Self {
            blobs: crate::blobs::Blobs::for_project(&paths, ctx.cwd()),
            cfg,
            paths,
            client,
            sources: sources.clone(),
            jobs,
            wakes,
            perms,
            boundary,
            ctx,
            catalog,
            mcp,
            mcp_reload,
            manifest,
            context,
            groups,
            journal: Arc::new(writer),
            unsent,
            usage: totals.billed().clone(),
            last_prompt_tokens: totals.last_prompt,
            last_request_at: None,
            window_seen: None,
            effort,
            bytes_per_token,
            learn,
            cancel_tx,
            notes: Coalescer::default(),
            prefix: prefix::Tracker::default(),
        })
    }
}

/// The ratio the session last measured: the newest request and the usage
/// that answered it. A resumed process starts with it instead of the 4.0
/// guess; sized by the guess, a dense prompt (logs run near 2.4 bytes a
/// token) passes the threshold and overflows the window (#218).
fn learned_ratio(entries: &[journal::Entry]) -> Option<f64> {
    let mut bytes = None;
    let mut ratio = None;
    for e in entries {
        match &e.event {
            Event::Request { bytes: b, .. } => bytes = Some(*b),
            Event::Usage { prompt, .. } => {
                if let Some(b) = bytes.take() {
                    ratio = limits::ratio(b, *prompt).or(ratio);
                }
            }
            _ => {}
        }
    }
    ratio
}

/// How long a blob must sit unreferenced before the sweep collects it. The
/// put → journal-append window is milliseconds, so this is generous margin
/// against a picture whose reference is still in flight from another session.
const SWEEP_GRACE_MS: u64 = 10 * 60 * 1000;

/// Issue #490's cleanup: delete the image blobs no journal row references.
/// On a background thread so it never touches the first frame, and
/// best-effort — a journal that cannot be read, or blobs that cannot be
/// deleted, simply mean no sweep this session.
fn spawn_blob_sweep(paths: Paths, cwd: std::path::PathBuf) {
    std::thread::spawn(move || {
        let file = journal::path(&paths, &cwd);
        let Ok(journal) = journal::Journal::read_only(&file) else { return };
        let Ok(refs) = journal.image_refs() else { return };
        let blobs = crate::blobs::Blobs::for_project(&paths, &cwd);
        let _ = blobs.reclaim(&refs, SWEEP_GRACE_MS, journal::now_ms());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(seq: i64, event: Event) -> journal::Entry {
        journal::Entry { seq, at_ms: 0, event }
    }

    fn request(bytes: u64) -> Event {
        Event::Request { model: "m".into(), bytes, n_tools: 0, tools: vec![] }
    }

    fn usage(prompt: u64) -> Event {
        Event::Usage { prompt, completion: 1, cached: 0, cache_write: 0, cost: None, served: None }
    }

    #[test]
    fn a_resumed_session_keeps_the_ratio_its_last_request_measured() {
        // #218: dense content (2.5 bytes a token) at a 64k window. Each user
        // turn is a new process; sized at the 4.0 default, its first request
        // passed the threshold and then the window.
        let entries = [entry(1, request(100_000)), entry(2, usage(40_000))];
        assert_eq!(learned_ratio(&entries), Some(2.5));
    }

    #[test]
    fn a_small_or_unanswered_request_does_not_set_the_ratio() {
        assert_eq!(learned_ratio(&[entry(1, request(4_000)), entry(2, usage(900))]), None);
        // A request that failed has no usage; the next request must not be
        // paired with a later one's usage.
        let entries = [entry(1, request(400_000)), entry(2, request(4_000)), entry(3, usage(900))];
        assert_eq!(learned_ratio(&entries), None);
    }

    #[test]
    fn the_newest_measured_request_wins() {
        let entries =
            [entry(1, request(100_000)), entry(2, usage(50_000)), entry(3, request(120_000)), entry(4, usage(40_000))];
        assert_eq!(learned_ratio(&entries), Some(3.0));
    }

    #[test]
    fn optchat_refuses_a_window_under_65536_and_compact_accepts_any() {
        limits::check_window(crate::context::COMPACT, 4096, "small").expect("compact accepts any window");
        limits::check_window(crate::context::OPTCHAT, 65536, "big").expect("the minimum is enough");
        let err = limits::check_window(crate::context::OPTCHAT, 32000, "small").expect_err("a small window refuses");
        assert_eq!(err.to_string(), "context.optchat needs a context window of at least 65536 tokens; small has 32000");
    }
}
