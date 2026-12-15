//! `construct hub` behind the `hub` feature (#360, #361, #362): run the hub,
//! print its public key, show its status, invite, approve, deny or revoke
//! peers, open a pairing window, drive a peer's session (prompt, cancel,
//! session, answer), switch a peer's model (#390), push, list or remove a
//! connected peer's wake scripts (#421), or stop it. The logic lives in `construct-hub`;
//! this only maps arguments onto it and prints the answers.

mod invite;
mod model;
mod script;
mod session;
pub(super) mod tool;
pub(super) mod tui;

pub(super) use invite::invite;

use anyhow::{Result, bail};
use construct_core::config::{Config, Paths};
use construct_hub::control::{self, Request, Response};
use construct_hub::invite::parse_span;
use construct_hub::registry::State;
use construct_hub::server::{DEFAULT_LISTEN, DEFAULT_PORT};
use construct_hub::tailnet;
use construct_hub::{Files, Options, Status, offline, service};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(clap::Args)]
pub(super) struct HubArgs {
    #[command(subcommand)]
    cmd: Option<HubCmd>,
    /// Address peers dial (`host:port`; default loopback, or
    /// `CONSTRUCT_HUB_LISTEN`). Give the tailnet or LAN address for a real
    /// drop; `tailscale` (or `tailscale:<port>`) is this machine's tailnet IP.
    #[arg(long, global = true)]
    listen: Option<String>,
}

#[derive(clap::Subcommand)]
enum HubCmd {
    /// Install and start a per-user hub service using this home and --listen.
    #[command(long_flag = "install")]
    Install,
    /// Stop and remove the service, keeping the key and peer registry.
    #[command(long_flag = "uninstall")]
    Uninstall,
    /// Enable and start the installed hub service.
    Start,
    /// Entry point for the service manager.
    #[command(hide = true, long_flag = "managed")]
    Managed,
    /// Print the controller's public key (created on first use). Back up
    /// `$CONSTRUCT_HOME/hub.key`: losing it orphans every peer.
    Key,
    /// Show the hub and its peers, whether or not a hub is running.
    Status {
        /// Print JSON instead of lines.
        #[arg(long)]
        json: bool,
    },
    /// Stop the hub. A managed hub stays disabled until `hub start`.
    Stop,
    /// Expect a peer and print the one-line command that joins it: a
    /// single-use token that pins the peer's key on first connect.
    Invite {
        /// The peer id (letters, digits, `-`, `_`, `.`).
        id: String,
        /// How long the token stays valid (`90s`, `15m`, `2h`, `1d`).
        #[arg(long, default_value = "15m", value_parser = parse_span)]
        expires: u64,
        /// The URL the peer dials, if not the hub's listen address.
        #[arg(long)]
        url: Option<String>,
        /// Print JSON instead of the command.
        #[arg(long)]
        json: bool,
    },
    /// List joins waiting for approval, with the code each peer shows.
    Pending,
    /// Approve the join waiting under this id (check its code first).
    Approve { id: String },
    /// Turn away the join waiting under this id.
    Deny { id: String },
    /// Revoke a peer: its key is refused from now on, and a connected peer
    /// deletes its key and stops.
    Revoke { id: String },
    /// Send a prompt to a peer's session; it runs on the peer even if this
    /// command, the link or the hub goes away.
    Prompt {
        id: String,
        #[arg(required = true)]
        text: Vec<String>,
        /// Wait for the turn to end and print the session.
        #[arg(long)]
        wait: bool,
    },
    /// Cancel the turn running on a peer.
    Cancel {
        id: String,
        /// A wake lane's session id (`construct hub sessions` lists them).
        #[arg(long)]
        session: Option<String>,
    },
    /// Switch the model a peer with `llm = "hub"` uses: its next model call
    /// goes to this selector, resolved in this host's config. `--clear` goes
    /// back to the model the peer asks for; with neither, show it.
    Model {
        id: String,
        /// A selector this host's config resolves (`provider/model`, a catalog id).
        #[arg(conflicts_with = "clear")]
        model: Option<String>,
        /// Remove the override.
        #[arg(long)]
        clear: bool,
    },
    /// Show a peer's session: its turn, transcript and open questions.
    Session {
        id: String,
        /// Show this wake lane instead of the interactive session.
        #[arg(long)]
        session: Option<String>,
        /// Print JSON instead of lines.
        #[arg(long)]
        json: bool,
    },
    /// List a peer's sessions: the interactive one and the wake lanes it
    /// started on its own, with the ones that need a human marked.
    Sessions {
        id: String,
        /// Print JSON instead of lines.
        #[arg(long)]
        json: bool,
    },
    /// Answer a peer's permission question with an option it offers
    /// (`once`, `session`, `always`, `deny`, …).
    Answer {
        id: String,
        option: String,
        /// Which open question (1-based), when more than one is open.
        #[arg(long)]
        question: Option<usize>,
        /// The wake lane asking; `--question` then counts within it.
        #[arg(long)]
        session: Option<String>,
    },
    /// Push, list or remove a connected peer's wake scripts; a push is
    /// live on the peer's next event, with no restart.
    Script {
        #[command(subcommand)]
        cmd: script::ScriptCmd,
    },
    /// Let peers the hub does not expect wait for approval for a while.
    Pair {
        /// How long the window stays open (`90s`, `10m`, `1h`).
        #[arg(long = "for", default_value = "10m", value_parser = parse_span)]
        span: u64,
        /// Close the window now.
        #[arg(long, conflicts_with = "span")]
        close: bool,
    },
}

impl HubArgs {
    /// A broken model or webhook config must not prevent shutting down or
    /// inspecting the service.
    pub(super) fn local_control(&self) -> bool {
        matches!(self.cmd, Some(HubCmd::Stop | HubCmd::Status { .. } | HubCmd::Uninstall))
    }
}

const NO_HUB: &str = "no hub is running for this home; start it with `construct hub`";

pub(super) async fn run(cfg: Config, paths: &Paths, args: HubArgs) -> Result<()> {
    let files = Files::new(&paths.home);
    let listen = args.listen.or_else(|| std::env::var("CONSTRUCT_HUB_LISTEN").ok().filter(|s| !s.is_empty()));
    let Some(cmd) = args.cmd else {
        let listen = tailnet::resolve_listen(listen.as_deref().unwrap_or(DEFAULT_LISTEN), DEFAULT_PORT)?;
        return construct_hub::serve(Options { home: paths.home.clone(), listen, cfg }, |s| {
            eprintln!("construct hub: peers dial {}", s.listen.as_deref().unwrap_or("?"));
            eprintln!("construct hub: key {}", s.key.as_deref().unwrap_or("?"));
            eprintln!("construct hub: control socket {}", s.socket);
        })
        .await;
    };
    match cmd {
        HubCmd::Install => {
            let previous = service::Installation::load(&files)?.map(|job| job.listen);
            service::install(&files, listen.or(previous).unwrap_or_else(|| DEFAULT_LISTEN.into()))?;
        }
        HubCmd::Uninstall => service::uninstall(&files)?,
        HubCmd::Start => {
            let current = status(&files).await?;
            if current.running && !current.readiness.is_some_and(|r| r.managed) {
                bail!("stop the foreground hub before starting the service");
            }
            service::start(&files)?;
        }
        HubCmd::Managed => construct_hub::server::serve_managed(files, cfg).await?,
        HubCmd::Key => println!("{}", files.keypair()?.public().to_hex()),
        HubCmd::Status { json } => {
            let status = status(&files).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&status)?);
            } else {
                print!("{}", status.render(now()));
            }
        }
        HubCmd::Stop => {
            if status(&files).await?.readiness.is_some_and(|r| r.managed) {
                service::stop(&files)?;
            } else {
                expect_ok(ask(&files, &Request::Stop).await?)?;
            }
            println!("hub: stopping");
        }
        HubCmd::Invite { id, expires, url, json } => {
            let reply = invite(&files, &id, expires, url, listen).await?;
            invite::print_invite(&reply, expires, json)?;
        }
        HubCmd::Pending => {
            let status = status(&files).await?;
            let waiting: Vec<_> = status.peers.iter().filter(|p| p.peer.state == State::Pending).collect();
            if waiting.is_empty() {
                println!("no joins are waiting{}", if status.running { "" } else { " (no hub is running)" });
            }
            for p in waiting {
                let code = p.code.as_deref().unwrap_or("?");
                let from = p.remote.as_deref().unwrap_or("?");
                println!("{}  code {code}  from {from}  `construct hub approve {}`", p.peer.id, p.peer.id);
            }
        }
        HubCmd::Approve { id } => {
            expect_ok(ask(&files, &Request::Approve { id: id.clone() }).await?)?;
            println!("hub: {id} approved and pinned");
        }
        HubCmd::Deny { id } => {
            expect_ok(ask(&files, &Request::Deny { id: id.clone() }).await?)?;
            println!("hub: {id} denied");
        }
        HubCmd::Revoke { id } => {
            match ask(&files, &Request::Revoke { id: id.clone() }).await? {
                Some(resp) => expect_ok(Some(resp))?,
                None => offline::revoke(&files, &id)?,
            }
            println!("hub: {id} revoked");
        }
        HubCmd::Prompt { id, text, wait } => session::prompt(&files, id, text.join(" "), wait).await?,
        HubCmd::Cancel { id, session: lane } => session::cancel(&files, id, lane).await?,
        HubCmd::Model { id, model, clear } => model::run(&files, &cfg, &id, model, clear).await?,
        HubCmd::Session { id, session: lane, json } => session::show(&files, id, lane, json).await?,
        HubCmd::Sessions { id, json } => session::list(&files, id, json).await?,
        HubCmd::Answer { id, option, question, session: lane } => {
            session::answer(&files, id, option, question, lane).await?;
        }
        HubCmd::Script { cmd } => script::run(&files, cmd).await?,
        HubCmd::Pair { span, close } => {
            let secs = if close { 0 } else { span };
            expect_ok(ask(&files, &Request::Pair { secs }).await?)?;
            if close {
                println!("hub: pairing window closed");
            } else {
                println!(
                    "hub: pairing window open for {}; `construct hub pending` shows who asks",
                    construct_hub::status::left(secs)
                );
            }
        }
    }
    Ok(())
}

pub(super) async fn status(files: &Files) -> Result<Status> {
    match ask(files, &Request::Status).await? {
        Some(resp) => match resp.status {
            Some(s) => Ok(*s),
            None => bail!("hub: {}", resp.error.unwrap_or_else(|| "no status in the reply".into())),
        },
        None => Status::offline(files),
    }
}

fn expect_ok(resp: Option<Response>) -> Result<()> {
    match resp {
        Some(r) if r.ok => Ok(()),
        Some(r) => bail!("hub: {}", r.error.unwrap_or_default()),
        None => bail!(NO_HUB),
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Ask the running hub, if any. A home too deep for a unix socket can have no
/// running hub, so it reads as "not running" rather than a connect error.
async fn ask(files: &Files, req: &Request) -> Result<Option<Response>> {
    match files.checked_socket() {
        Ok(socket) => control::request(&socket, req).await,
        Err(_) => Ok(None),
    }
}
