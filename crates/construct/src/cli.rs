//! The command line: clap types and the subcommand bodies. `main.rs` only
//! handles the sandbox helper and calls [`run`].

#[cfg(feature = "hub")]
mod build;
mod config_view;
mod docs;
mod doctor;
mod evals;
mod features;
mod headless;
#[cfg(feature = "hub")]
mod hub;
mod learning;
mod mcp_cmd;
#[cfg(feature = "peer")]
mod peer;
mod prompt;
mod providers;
mod resume;
mod secrets_cmd;
mod sessions;
mod settings;
mod sources;
mod stamped;
mod watch;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use construct_core::config::Paths;
use construct_core::{acp, home, llm, manifest, memory, skills, tools};
use resume::resolve_resume;
use sources::{Scripts, peer_hub, tool_sources, wake_sources};
use std::io::{IsTerminal, Read};

#[derive(Parser)]
#[command(name = "construct", version, about = "A lean, self-improving agent harness")]
struct Cli {
    /// Continue the latest session in this directory.
    #[arg(short = 'c', long = "continue", global = true)]
    cont: bool,
    /// Browse sessions, or resume a session by id.
    #[arg(long, global = true, num_args = 0..=1, conflicts_with = "cont")]
    resume: Option<Option<String>>,
    /// Override the model for this run.
    #[arg(short, long, global = true)]
    model: Option<String>,
    /// Override the permission mode for this run (default, auto, strict).
    #[arg(long = "mode", alias = "permissions", global = true, value_parser = ["default", "auto", "strict"])]
    mode: Option<String>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run one prompt headless and print the answer ("-" reads stdin).
    Run {
        prompt: Vec<String>,
        /// Emit every event as JSON lines.
        #[arg(long)]
        json: bool,
        /// Skip the learning pass at the end.
        #[arg(long)]
        no_learn: bool,
    },
    /// Run the learning pass (normally started in the background).
    Learn {
        #[arg(long)]
        session: Option<String>,
        /// Also run the skill curator now.
        #[arg(long)]
        curate: bool,
        /// Print learning cost and skill outcome summary without running a new pass.
        #[arg(long)]
        report: bool,
    },
    /// Store or inspect secrets (secretspec: env, then OS keyring; a Deck guest stores none).
    Secrets {
        #[command(subcommand)]
        cmd: secrets_cmd::SecretsCmd,
    },
    /// Manage MCP servers: OAuth authorization and status.
    Mcp(mcp_cmd::McpArgs),
    /// List, pin or unpin skills.
    Skills {
        #[arg(value_parser = ["list", "pin", "unpin", "show", "report"], default_value = "list")]
        action: String,
        name: Option<String>,
    },
    /// Read this project's journal.
    Sessions {
        #[command(subcommand)]
        cmd: sessions::SessionsCmd,
    },
    /// Search the endpoint's model list (OpenRouter: windows and prices).
    Models {
        /// Words the id or name must contain.
        query: Vec<String>,
        /// Fetch again even if the cached list is fresh.
        #[arg(long)]
        refresh: bool,
        /// Most rows to print.
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// List the providers, or probe one (`test <name>`).
    Providers {
        #[command(subcommand)]
        cmd: Option<providers::ProvidersCmd>,
    },
    /// Probe a model for faults in its template, tool calls and cache (`--model <provider>/<id>`).
    Doctor {
        /// Print the findings as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show memory.
    Memory,
    /// Show the config path and current settings.
    Config,
    /// Print a reference built from this binary: settings, tools or mcp (omit the topic for a list).
    Docs { topic: Option<String> },
    /// Show the system prompt a session here starts with: its sections, their sizes and what is left out.
    Prompt(prompt::PromptArgs),
    /// Print what this build and config would run as JSON: git sha, binary
    /// and config hashes, tools. Benchmarks record it with every result.
    Manifest,
    /// Run the learning gate on JSON lines from stdin
    /// ({"users","errors","loaded"}). For gate evals.
    #[command(hide = true)]
    Gate,
    /// Run the permission risk analyzer and Tier 2 Jev classifier on JSON lines
    /// from stdin (`{"user_request","tool","command","paths","cwd"}`). For `bench/jev/` evals.
    #[command(hide = true)]
    PermEval,
    /// Serve construct as an Agent Client Protocol agent on stdin and stdout.
    Acp,
    /// Run the standalone headless wake watcher (`[[wakes]]`, no hub required).
    Watch(watch::WatchArgs),
    /// Emit a wake event to a running watcher or list configured triggers.
    Wake(watch::WakeArgs),
    /// Run the hub peers dial home to, or manage it (`invite`, `approve`, `revoke`, …).
    #[cfg(feature = "hub")]
    Hub(hub::HubArgs),
    /// Join a hub as a peer and follow it. A stamped binary does this with no arguments.
    #[cfg(feature = "peer")]
    Peer(peer::PeerArgs),
    /// Stamp a drop-and-run peer binary for this home's hub; never a secret.
    #[cfg(feature = "hub")]
    Build(build::BuildArgs),
}

/// Parse the command line and run the subcommand.
pub fn run() -> Result<()> {
    let cli = Cli::parse_from(stamped::argv());
    if cli.resume == Some(None)
        && (cli.cmd.is_some() || !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal())
    {
        bail!("--resume without an ID requires an interactive terminal; use --resume <id>");
    }
    let paths = Paths::resolve()?;
    // Best effort: a home construct can't secure still works, as before.
    if let Ok(home::Outcome::Tightened { from, to }) = home::make_private(&paths.home) {
        eprintln!("construct: made {} private ({from:o} -> {to:o}); see docs/adr/0021", paths.home.display());
    }
    let cfg = settings::load(&cli, &paths)?;
    // Every model call this process makes counts against `[budget]` (#418).
    construct_core::budget::limit_this_process(&cfg.budget);
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().worker_threads(4).build()?;
    let cmd = stamped::command(cli.cmd)?;
    match cmd {
        None => {
            let resume = resolve_resume(
                &cli.resume,
                cli.cont,
                &paths,
                std::io::stdin().is_terminal() && std::io::stdout().is_terminal(),
            )?;
            let (sources, hub) = (tool_sources(&cfg, None), peer_hub(&paths));
            rt.block_on(construct_tui::run(cfg, paths, resume, cli.resume == Some(None), cli.model, sources, hub))
        }
        Some(Cmd::Run { prompt, json, no_learn }) => {
            headless::warn_unsandboxed(&cfg);
            let resume = resolve_resume(&cli.resume, cli.cont, &paths, false)?;
            let mut text = prompt.join(" ");
            if text == "-" || (text.is_empty() && !std::io::stdin().is_terminal()) {
                text.clear();
                std::io::stdin().read_to_string(&mut text)?;
            }
            if text.trim().is_empty() {
                bail!("nothing to run: pass a prompt");
            }
            let sources = tool_sources(&cfg, None);
            rt.block_on(headless::run(
                cfg,
                paths,
                resume,
                headless::Prompt { text, json, learn: !no_learn },
                cli.model,
                sources,
            ))
        }
        Some(Cmd::Acp) => {
            headless::warn_unsandboxed(&cfg);
            let sources = tool_sources(&cfg, None);
            rt.block_on(acp::stdio::run(cfg, paths, sources))
        }
        Some(Cmd::Watch(args)) => {
            headless::warn_unsandboxed(&cfg);
            let scripts = Scripts::for_home(&cfg);
            let sources = tool_sources(&cfg, Some(&scripts));
            rt.block_on(watch::run_watch(cfg, paths, sources, wake_sources(&scripts), scripts, args))
        }
        Some(Cmd::Wake(args)) => rt.block_on(watch::run_wake(&cfg, &paths, args)),
        Some(Cmd::Learn { session, curate, report }) => rt.block_on(learning::run(cfg, paths, session, curate, report)),
        Some(Cmd::Secrets { cmd }) => secrets_cmd::run(cmd),
        Some(Cmd::Mcp(args)) => rt.block_on(mcp_cmd::run(&cfg, args)),
        Some(Cmd::Skills { action, name }) => {
            if action == "report" {
                return learning::skills_report(&paths);
            }
            let lib = skills::Library::new(&paths);
            match (action.as_str(), name) {
                ("list", _) => {
                    let usage = lib.usage();
                    for s in lib.list() {
                        let u = usage.get(&s.name).cloned().unwrap_or_default();
                        println!(
                            "{}{}  ({} views)  {}",
                            s.name,
                            if u.pinned { " 📌" } else { "" },
                            u.views,
                            s.description
                        );
                    }
                }
                ("show", Some(n)) => println!("{}", lib.view(&n, None).map_err(anyhow::Error::msg)?),
                ("pin" | "unpin", Some(n)) => skills::Stack::new(&paths, None)
                    .writable(Some(&n), None)
                    .and_then(|w| w.pin(&n, action == "pin"))
                    .map_err(anyhow::Error::msg)?,
                _ => bail!("{action} needs a skill name"),
            }
            Ok(())
        }
        Some(Cmd::Sessions { cmd }) => sessions::run(&cfg, &paths, cmd, &tool_sources(&cfg, None)),
        Some(Cmd::Models { query, refresh, limit }) => rt.block_on(async {
            // No key means no request and no OpenRouter rows (#355).
            llm::overlay::check_default_list(&cfg, &cfg.endpoint().name)?;
            let (ep, how) = (cfg.endpoint(), cfg.discovery(&cfg.endpoint().name));
            let key = if ep.name == construct_core::providers::DEFAULT { None } else { ep.key() };
            let models = llm::discover::refresh(&llm::Client::new(&ep, key)?, &paths, refresh, how).await?;
            println!("{}", llm::catalog::listing(&models, &query.join(" "), limit));
            Ok(())
        }),
        Some(Cmd::Providers { cmd }) => rt.block_on(providers::run(&cfg, &paths, cmd)),
        Some(Cmd::Doctor { json }) => rt.block_on(doctor::run(&cfg, json)),
        Some(Cmd::Memory) => {
            let store = memory::Store::new(&paths, &cfg.memory).with_project(&paths, &std::env::current_dir()?);
            let block = store.prompt_block();
            println!("{}", if block.is_empty() { "memory is empty".into() } else { block });
            Ok(())
        }
        Some(Cmd::Gate) => rt.block_on(evals::gate(cfg)),
        Some(Cmd::PermEval) => rt.block_on(evals::perm_eval(cfg)),
        Some(Cmd::Config) => config_view::show(&cfg, &paths, &std::env::current_dir()?),
        Some(Cmd::Docs { topic }) => docs::run(&cfg, topic.as_deref()),
        Some(Cmd::Prompt(_)) if cli.cont || cli.resume.is_some() => {
            bail!("construct prompt shows a new session's prompt; for a past one use `construct prompt --session <id>`")
        }
        Some(Cmd::Prompt(args)) => prompt::run(&cfg, &paths, &args, &tool_sources(&cfg, None)),
        Some(Cmd::Manifest) => {
            let catalog =
                tools::Catalog::build_extended(&cfg.tools, None, &tools::Deck::default(), &tool_sources(&cfg, None))?;
            let m = manifest::Manifest::new(&cfg, catalog.names()).with_features(features::FEATURES).with_binary_hash();
            println!("{}", serde_json::to_string_pretty(&m)?);
            Ok(())
        }
        #[cfg(feature = "hub")]
        Some(Cmd::Hub(args)) => rt.block_on(hub::run(cfg, &paths, args)),
        #[cfg(feature = "peer")]
        Some(Cmd::Peer(args)) => {
            headless::warn_unsandboxed(&cfg);
            let scripts = Scripts::for_home(&cfg);
            let sources = tool_sources(&cfg, Some(&scripts));
            rt.block_on(peer::run(cfg, paths, sources, wake_sources(&scripts), scripts, args))
        }
        #[cfg(feature = "hub")]
        Some(Cmd::Build(args)) => rt.block_on(build::run(&paths, args)),
    }
}
