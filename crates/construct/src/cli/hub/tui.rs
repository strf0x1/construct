//! The TUI's `PeerHub` over the hub's control socket (#365, ADR 0074).
//!
//! The TUI never names `construct-hub` (ADR 0069); this maps its three calls
//! onto control-socket requests and the hub's rows onto the TUI's. The design
//! choice: each call opens its own connection, so a hub that starts or stops
//! while the TUI runs is simply found or missed on the next poll.

use construct_core::event::Event;
use construct_core::hub_state::{Connectivity, HubFacts, classify};
use construct_core::permission::{SecretReply, SudoPrompt};
use construct_hub::Files;
use construct_hub::control::{self, Request, Response};
use construct_hub::registry::{Registry, State};
use construct_hub::status::PeerStatus;
use construct_hub::view::FeedCursor;
use construct_tui::{Act, Lane, PeerHub, PeerRow, PeerSession, Question, Standing};

pub(in crate::cli) struct Socket {
    files: Files,
    path: std::path::PathBuf,
}

impl Socket {
    pub(in crate::cli) fn new(paths: &construct_core::config::Paths) -> Self {
        let files = Files::new(&paths.home);
        let path = files.socket();
        Self { files, path }
    }

    async fn ask(&self, req: &Request) -> Result<Response, String> {
        match control::request(&self.path, req).await {
            Ok(Some(r)) if r.ok => Ok(r),
            Ok(Some(r)) => Err(r.error.unwrap_or_else(|| "the hub refused".into())),
            Ok(None) => Err("no hub is running for this home".into()),
            Err(e) => Err(format!("{e:#}")),
        }
    }
}

fn row(p: PeerStatus, cached: bool) -> PeerRow {
    let model = p.model().map(|(m, set)| (m.to_string(), set));
    let connectivity = p.connectivity.unwrap_or(if p.online { Connectivity::Connected } else { Connectivity::Unknown });
    let disconnected_at = p.peer.disconnected_at;
    let last_confirmed = p.last_confirmed.or_else(|| Registry::last_confirmed(&p.peer));
    PeerRow {
        model,
        llm_mode: p.llm_mode,
        version: p.version,
        lanes: p
            .lanes
            .into_iter()
            .map(|l| Lane { session: l.session, state: l.state, turn: l.turn, stop: l.stop, attention: l.attention })
            .collect(),
        standing: match p.peer.state {
            State::Expected => Standing::Expected,
            State::Pending => Standing::Pending,
            State::Pinned => Standing::Pinned,
            State::Revoked => Standing::Revoked,
        },
        id: p.peer.id,
        online: p.online,
        working: p.working,
        last_seen: p.peer.last_seen,
        connectivity,
        last_confirmed,
        disconnected_at,
        cached,
        remote: p.remote,
        code: p.code,
        expires: p.expires,
        questions: p
            .questions
            .into_iter()
            .map(|q| {
                let labels = q.labels.into_iter().chain(std::iter::repeat(String::new()));
                Question { title: q.title, options: q.options.into_iter().zip(labels).collect() }
            })
            .collect(),
        sudo: p.sudo.map(|s| Box::new(SudoPrompt { request: s.request, ask: s.ask })),
    }
}

#[async_trait::async_trait]
impl PeerHub for Socket {
    async fn snapshot(&self) -> (construct_core::hub_state::HubView, Vec<PeerRow>) {
        match super::status(&self.files).await {
            Ok(status) => {
                let view = status.view();
                let cached = view.state.is_cached();
                let rows = status.peers.into_iter().map(|p| row(p, cached)).collect();
                (view, rows)
            }
            Err(e) => (classify(&HubFacts { socket_error: Some(format!("{e:#}")), ..HubFacts::default() }), Vec::new()),
        }
    }

    async fn act(&self, act: Act) -> Result<(), String> {
        if matches!(act, Act::StartHub) {
            return construct_hub::service::start_quiet(&self.files).map_err(|e| format!("{e:#}"));
        }
        let req = match act {
            Act::StartHub => unreachable!("handled above"),
            Act::Approve(id) => Request::Approve { id },
            Act::Deny(id) => Request::Deny { id },
            Act::Prompt { id, session, text } => Request::Prompt { id, text, session },
            Act::Cancel { id, session } => Request::Cancel { id, session, by: Some("user".into()) },
            Act::New { id } => Request::New { id },
            Act::Model { id, model } => Request::Model { id, model },
            Act::Answer { id, question, title, option } => {
                Request::Answer { id, option, question: Some(question), title: Some(title), session: None }
            }
        };
        self.ask(&req).await.map(|_| ())
    }

    async fn secret(&self, id: &str, request: u64, input: SecretReply) -> Result<(), String> {
        let answer = match input {
            SecretReply::Secret(password) => control::SecretAnswer::Secret { password: password.to_string() },
            SecretReply::Denied => control::SecretAnswer::Deny,
            SecretReply::Cancelled => control::SecretAnswer::Cancel,
            SecretReply::Unsupported => return Err("this build cannot prompt for a peer sudo password".into()),
        };
        let req = Request::SecretAnswer { id: id.to_string(), request, answer };
        self.ask(&req).await.map(|_| ())
    }

    async fn session(&self, id: &str, lane: Option<&str>, cursor: Option<(u64, u64)>) -> Result<PeerSession, String> {
        let feed = Some(cursor.map_or(FeedCursor { epoch: 0, seq: 0 }, |(epoch, seq)| FeedCursor { epoch, seq }));
        let r = self.ask(&Request::Session { id: id.to_string(), session: lane.map(str::to_string), feed }).await?;
        let v = r.session.ok_or_else(|| "hub returned no session".to_string())?;
        let state = v.turn.as_ref().and_then(|t| t["state"].as_str()).map(str::to_string);
        let turn = v.turn.as_ref().and_then(|t| t["turn"].as_u64());
        let stop = v.turn.as_ref().and_then(|t| t["stopReason"].as_str()).map(str::to_string).or(v.last);
        let (epoch, seq, full, events) = match v.feed {
            Some(f) => {
                let events = f.events.into_iter().filter_map(|val| serde_json::from_value::<Event>(val).ok()).collect();
                (f.epoch, f.seq, f.full, events)
            }
            None => (0, 0, true, vec![]),
        };
        let (started_at, last_at, activity) = match v.activity {
            Some(a) => (a.started_at, a.last_at, a.detail),
            None => (None, None, None),
        };
        Ok(PeerSession {
            attached: v.attached,
            session: v.session,
            cwd: v.cwd,
            state,
            turn,
            stop,
            prompt: v.prompt,
            error: v.error,
            wake: v.wake,
            version: v.version,
            started_at,
            last_at,
            activity,
            epoch,
            seq,
            full,
            events,
        })
    }
}
