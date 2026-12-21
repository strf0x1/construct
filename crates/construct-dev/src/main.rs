//! The developer CLI: scripted or recording model endpoint, pty driver,
//! ACP/MCP fakes, and the `cargo xtask` gates.
use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use construct_dev::{acp_fake, drive, mcp_fake, serve};
use std::io::Read;
use std::path::PathBuf;

mod arch;
mod contract;
mod deps;
mod feature_map;
mod scratch;
mod xtask;

#[derive(Parser)]
#[command(name = "construct-dev", about = "Drive and observe construct (and other harnesses) end to end")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Serve an OpenAI-compatible endpoint: scripted, or a recording proxy.
    Serve {
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// JSON file with {"steps": [...]} (see serve.rs).
        #[arg(long)]
        script: Option<PathBuf>,
        /// After the script, answer with this call N times: '{"call":"read","args":{"path":"x"}}' N
        #[arg(long, num_args = 2, value_names = ["STEP", "N"])]
        repeat: Option<Vec<String>>,
        /// Forward to this base URL (e.g. https://openrouter.ai/api/v1).
        #[arg(long)]
        upstream: Option<String>,
        /// Env var holding the upstream key.
        #[arg(long, default_value = "OPENROUTER_API_KEY")]
        key_env: String,
        /// Resolve this upstream key through SecretSpec (env or OS keyring).
        #[arg(long, conflicts_with = "key_env", requires = "upstream")]
        key_secret: Option<String>,
        #[arg(long)]
        log: Option<PathBuf>,
        /// Save every request body here.
        #[arg(long)]
        dump: Option<PathBuf>,
        #[arg(long, default_value_t = 2)]
        chunk_ms: u64,
        /// Simulate a provider prefix cache in usage (costs time per request).
        #[arg(long)]
        cache: bool,
        /// Write the bound port to this file once listening.
        #[arg(long)]
        port_file: Option<PathBuf>,
        /// Reject prompts over this many tokens, as a model with this context window would.
        #[arg(long)]
        window: Option<u64>,
    },
    /// Fetch one settled OrcaRouter receipt using the proxy's credential source.
    OrcaReceipt {
        request_id: String,
        #[arg(long, conflicts_with = "key_env")]
        key_secret: Option<String>,
        #[arg(long)]
        key_env: Option<String>,
    },
    /// A tiny stdio MCP server (tools: add, echo) for tests.
    McpFake(mcp_fake::Opts),
    /// A scripted ACP agent on stdio (one permission request) for tests.
    AcpFake(acp_fake::Opts),
    /// Run a program in a pty and execute a drive script against it.
    Drive {
        /// Script file, or - for stdin.
        #[arg(long, default_value = "-")]
        script: String,
        #[arg(long, default_value_t = 120)]
        cols: u16,
        #[arg(long, default_value_t = 36)]
        rows: u16,
        /// KEY=VALUE environment for the program; an empty VALUE unsets KEY.
        #[arg(long = "env")]
        env: Vec<String>,
        #[arg(long)]
        cwd: Option<String>,
        /// Print timing metrics as JSON at the end.
        #[arg(long)]
        metrics: bool,
        #[arg(trailing_var_arg = true, required = true)]
        cmd: Vec<String>,
    },
    /// Print every reference between modules and crates as JSON: file, line, and the items it names.
    CodeGraph {
        /// Repository root to scan (`crates/*/src`).
        #[arg(default_value = ".")]
        root: PathBuf,
    },
    /// docs, map, fmt --check, clippy -D warnings, test --workspace, bench tests. Prints one line per gate, then `ok` or `FAILED <gate>`.
    Check {
        /// The inner loop: only the unit and contract tests of the crates the diff reaches. CI runs the rest.
        #[arg(long, conflicts_with = "affected")]
        quick: bool,
        /// A pull request in CI: as --quick, plus the end-to-end test files the diff reaches
        /// (crates/construct-dev/tests/affected.toml, ADR 0054).
        #[arg(long)]
        affected: bool,
        /// Leave out a gate by name (`bench`, `docs`, `test-it`, ...); repeatable.
        #[arg(long, value_name = "GATE")]
        skip: Vec<String>,
    },
    /// Run a long-lived child with a parent-death lifeline (#449): the child
    /// gets fd 3 and exits gracefully when this supervisor dies, including
    /// on `SIGKILL`. Recipes spawn hub/peer through this so a killed setup
    /// leaves no orphan; teardown kills the supervisor, not the child.
    #[cfg(unix)]
    Lifeline {
        /// The command to run, with its arguments.
        #[arg(trailing_var_arg = true, required = true)]
        cmd: Vec<String>,
    },
    /// Apply clippy's fixes, then cargo fmt.
    Fix,
    /// Re-record the golden snapshots (accepting an intended change) and list what changed.
    Snapshots,
    /// Regenerate the config doc table and the docs-site configuration reference.
    GenDocs,
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        #[cfg(unix)]
        Cmd::Lifeline { cmd } => {
            let (prog, args) = cmd.split_first().context("lifeline: no command given")?;
            let mut child = std::process::Command::new(prog);
            child.args(args);
            let _lifeline = construct_core::lifeline::attach(&mut child).context("lifeline: attach")?;
            let status = child.status().context("lifeline: spawn")?;
            std::process::exit(status.code().unwrap_or(1));
        }
        Cmd::Serve {
            port,
            script,
            repeat,
            upstream,
            key_env,
            key_secret,
            log,
            dump,
            chunk_ms,
            cache,
            port_file,
            window,
        } => {
            let (steps, side) = match script {
                Some(p) => {
                    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&p)?)?;
                    let side = serde_json::from_value(v["side"].clone()).unwrap_or_default();
                    (serde_json::from_value(v["steps"].clone()).context("parsing steps")?, side)
                }
                None => (vec![], vec![]),
            };
            let repeat_call = match repeat {
                Some(v) => Some((serde_json::from_str(&v[0]).context("parsing repeat step")?, v[1].parse()?)),
                None => None,
            };
            let key = match (upstream.is_some(), key_secret) {
                (true, Some(name)) => Some(serve::resolve_key(&name)?),
                (true, None) => std::env::var(&key_env).ok(),
                (false, _) => None,
            };
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(async move {
                let cfg = serve::Config {
                    script: steps,
                    side,
                    repeat_call,
                    upstream,
                    key,
                    log,
                    dump_dir: dump,
                    chunk_ms,
                    models_ms: 0,
                    bytes_per_token: 4.0,
                    cache,
                    window,
                };
                let (port, h) = serve::serve(cfg, port).await?;
                if let Some(f) = port_file {
                    std::fs::write(f, port.to_string())?;
                }
                eprintln!("listening on http://127.0.0.1:{port}/v1");
                let _ = h.await;
                Ok(())
            })
        }
        Cmd::OrcaReceipt { request_id, key_secret, key_env } => {
            print!(
                "{}",
                tokio::runtime::Runtime::new()?.block_on(serve::orca_receipt(
                    &request_id,
                    key_secret.as_deref(),
                    key_env.as_deref(),
                ))?
            );
            Ok(())
        }
        Cmd::McpFake(o) => mcp_fake::run(o),
        Cmd::AcpFake(o) => acp_fake::run(o),
        Cmd::CodeGraph { root } => {
            println!("{}", arch::code_graph(&root));
            Ok(())
        }
        Cmd::Check { quick, affected, skip } => {
            let mode = match (quick, affected) {
                (true, _) => xtask::Mode::Quick,
                (_, true) => xtask::Mode::Affected,
                _ => xtask::Mode::Full,
            };
            exit_with(xtask::check(mode, &skip)?)
        }
        Cmd::Fix => exit_with(xtask::fix()?),
        Cmd::Snapshots => exit_with(xtask::snapshots()?),
        Cmd::GenDocs => exit_with(xtask::gen_docs()?),
        Cmd::Drive { script, cols, rows, env, cwd, metrics, cmd } => {
            let text = if script == "-" {
                let mut s = String::new();
                std::io::stdin().read_to_string(&mut s)?;
                s
            } else {
                std::fs::read_to_string(&script)?
            };
            let env: Vec<(String, String)> =
                env.iter().filter_map(|kv| kv.split_once('=').map(|(k, v)| (k.to_string(), v.to_string()))).collect();
            let mut d = drive::Driver::spawn(&cmd, &env, cwd.as_deref(), cols, rows)?;
            let mut out = std::io::stdout();
            let r = drive::run_script(&mut d, &text, &mut out);
            d.kill();
            match r {
                Ok(m) => {
                    if metrics {
                        println!("{m}");
                    }
                    Ok(())
                }
                Err(e) => {
                    eprintln!("{e:#}");
                    std::process::exit(1);
                }
            }
        }
    }
}

fn exit_with(ok: bool) -> Result<()> {
    std::process::exit(if ok { 0 } else { 1 })
}
