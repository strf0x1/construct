//! `construct peer`'s answers to the hub's script requests (#421, #548,
//! `construct hub script push|list|remove`).
//!
//! The design choice: the peer acts on the same `WakeScripts` its wake bus
//! filters with and the same `ToolScripts` its sessions reload from
//! (`sources::Scripts`), off the link's task (compiling is blocking work),
//! and answers every request exactly once, so the hub's waiting client always
//! hears back while the link holds. A build without the `script` feature
//! still answers, with why it cannot.

use crate::cli::sources::Scripts;
use construct_peer::script::{Msg, Op, Reply};
use tokio::sync::mpsc;

/// Where the peer's wake script answers come from and go.
pub(super) struct Answers {
    scripts: Scripts,
    out: mpsc::UnboundedSender<Msg>,
}

impl Answers {
    /// The answers, and the end the link sends them from.
    pub(super) fn new(scripts: Scripts) -> (Self, mpsc::UnboundedReceiver<Msg>) {
        let (out, rx) = mpsc::unbounded_channel();
        (Self { scripts, out }, rx)
    }

    /// Carry out request `id` and queue its reply for the link.
    pub(super) fn answer(&self, id: u64, op: Op) {
        let scripts = self.scripts.clone();
        let out = self.out.clone();
        tokio::task::spawn_blocking(move || {
            let reply = run(&scripts, op);
            let _ = out.send(Msg::Reply { id, reply });
        });
    }
}

#[cfg(feature = "script")]
fn run(scripts: &Scripts, op: Op) -> Reply {
    use construct_peer::script::{Kind, Script, check_name};
    let shown = |s: construct_script::Status| Script { name: s.name, live: s.live, error: s.error };
    let kind = match &op {
        Op::Push { kind, .. } | Op::List { kind } | Op::Remove { kind, .. } => *kind,
    };
    macro_rules! role {
        ($lib:expr, $noun:literal) => {{
            let Some(lib) = $lib else {
                return Reply::error(concat!("this peer has no home to keep ", $noun, " scripts in"));
            };
            match op {
                Op::Push { name, source, .. } => match check_name(&name).and_then(|()| lib.push(&name, &source)) {
                    Ok(s) => {
                        eprintln!("peer: the hub pushed {} script {name}", $noun);
                        Reply::scripts(vec![shown(s)])
                    }
                    Err(e) => Reply::error(e),
                },
                Op::List { .. } => Reply::scripts(lib.list().into_iter().map(shown).collect()),
                Op::Remove { name, .. } => match check_name(&name).and_then(|()| lib.remove(&name)) {
                    Ok(()) => {
                        eprintln!("peer: the hub removed {} script {name}", $noun);
                        Reply::default()
                    }
                    Err(e) => Reply::error(e),
                },
            }
        }};
    }
    match kind {
        Kind::Wake => role!(scripts.wake.as_ref(), "wake"),
        Kind::Tool => role!(scripts.tools.as_ref(), "tool"),
    }
}

#[cfg(not(feature = "script"))]
fn run(_: &Scripts, _: Op) -> Reply {
    Reply::error("scripts are not supported in this build (it was built without the `script` feature)")
}
