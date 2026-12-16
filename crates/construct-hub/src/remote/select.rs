//! Which of a peer's sessions an operation acts on (#418): the interactive
//! session `Remote` drives, or one of its wake lanes.
//!
//! The design choice: leaving the session out means the interactive one,
//! as before lanes existed, except for the peer-wide question list, which
//! counts the interactive session's questions first so its numbering never
//! moves when a wake asks something.

use super::{MAX_UPDATES, Phase, Remote, lanes::Lanes};
use crate::questions::Questions;
use crate::view::{self, Activity, Answered, FeedCursor, Question, SessionView};
use construct_core::acp::{map, rpc};
use construct_core::event::Event;
use serde_json::json;

impl Remote {
    pub(super) fn initialized(&mut self, out: &mut Vec<String>) {
        match (self.session.clone(), self.cwd.clone()) {
            (Some(sid), Some(cwd)) => {
                let id = self.id();
                self.updates.clear();
                self.feed.reset();
                out.push(rpc::request(id, "session/load", json!({ "sessionId": sid, "cwd": cwd, "mcpServers": [] })));
                self.phase = Phase::Opening { id, load: true };
            }
            (Some(_), None) => self.phase = Phase::Failed("the peer reported no working directory".into()),
            (None, _) => {
                self.phase = Phase::Ready;
                self.advance(out);
            }
        }
    }

    /// Send what the session needs next: a session for a waiting prompt, or
    /// the prompt itself (again, with its key, after a reconnect).
    pub(super) fn advance(&mut self, out: &mut Vec<String>) {
        if self.phase != Phase::Ready || self.sent.is_some() {
            return;
        }
        let Some(p) = self.prompt.clone() else { return };
        let id = self.id();
        match (self.session.clone(), self.cwd.clone()) {
            (Some(sid), _) => {
                let meta = json!({ map::META_KEY: { map::IDEMPOTENCY_KEY: p.key } });
                let blocks = json!([{ "type": "text", "text": p.text }]);
                out.push(rpc::request(
                    id,
                    "session/prompt",
                    json!({ "sessionId": sid, "prompt": blocks, "_meta": meta }),
                ));
                self.sent = Some(id);
                view::show_prompt(&mut self.updates, &p.text, MAX_UPDATES);
                self.feed.show_prompt(&p.text);
            }
            (None, Some(cwd)) => {
                out.push(rpc::request(id, "session/new", json!({ "cwd": cwd, "mcpServers": [] })));
                self.phase = Phase::Opening { id, load: false };
            }
            (None, None) => self.phase = Phase::Failed("the peer reported no working directory".into()),
        }
    }

    /// Record a failed `session/new` or `session/load`: drop any waiting prompt
    /// so the peer does not stay stuck `working`, emit an `Event::Error` into
    /// the feed, and leave `session/new` failures `Ready` so a later prompt can
    /// retry once the peer's config or hub model override is fixed.
    pub(super) fn fail_open(&mut self, load: bool, reason: String) {
        let what = if load { "session/load" } else { "session/new" };
        let msg = format!("{what}: {reason}");
        let stop = format!("error: {msg}");
        self.feed.push_event(Event::Error { message: msg.clone() });
        self.answered = self.prompt.take().map(|p| Answered {
            key: p.key,
            stop: stop.clone(),
            turn: self.turn,
            reply: String::new(),
            cancelled_by: None,
        });
        self.last = Some(stop);
        self.cancelled_by = None;
        self.feed.clear_activity();
        self.phase = if load { Phase::Failed(msg) } else { Phase::Ready };
    }

    pub(crate) fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    pub(crate) fn activity(&self) -> Option<Activity> {
        self.feed.activity()
    }

    /// Queue or send a prompt into `session` (default: interactive).
    pub(crate) fn prompt_in(
        &mut self,
        session: Option<&str>,
        text: String,
        key: String,
    ) -> Result<Vec<String>, String> {
        if let Some(sid) = self.lane(session)? {
            if matches!(self.phase, Phase::Detached) {
                return Err("the peer is not attached".into());
            }
            let id = self.id();
            return self.lanes.prompt(&sid, text, key, id).map(|line| vec![line]);
        }
        self.prompt(text, key)
    }

    /// Cancel the running turn in `session` (default: the interactive one).
    /// A prompt waiting on its first session cannot have reached the peer
    /// yet, so it is dropped here and answered as cancelled (#366).
    pub(crate) fn cancel(&mut self, session: Option<&str>, by: Option<String>) -> Result<Vec<String>, String> {
        if let Some(sid) = self.lane(session)? {
            return match self.phase {
                Phase::Ready | Phase::Opening { .. } => {
                    Ok(vec![rpc::notification("session/cancel", json!({ "sessionId": sid }))])
                }
                _ => Err("the peer is not attached; its turn keeps running".into()),
            };
        }
        if matches!(self.phase, Phase::Opening { load: false, .. } | Phase::Failed(_))
            && let Some(p) = self.prompt.take()
        {
            let stop = "cancelled".to_string();
            self.feed.clear_activity();
            self.answered = Some(Answered {
                key: p.key,
                stop: stop.clone(),
                turn: self.turn,
                reply: String::new(),
                cancelled_by: by,
            });
            self.last = Some(stop);
            return Ok(vec![]);
        }
        match (&self.phase, &self.session) {
            (Phase::Ready, Some(sid)) => {
                self.cancelled_by = by;
                Ok(vec![rpc::notification("session/cancel", json!({ "sessionId": sid }))])
            }
            (Phase::Ready, None) => Err("no session yet".into()),
            _ => Err("the peer is not attached; its turn keeps running".into()),
        }
    }

    /// Start a fresh session on the peer, closing the one it runs now (#540):
    /// `session/close` retires the old session and cancels any turn in it; the
    /// next prompt (or `advance`) opens a new one. Refused while a prompt runs.
    pub(crate) fn restart(&mut self) -> Result<Vec<String>, String> {
        if self.prompt.is_some() {
            return Err("a prompt is still running; cancel it or wait".into());
        }
        if !matches!(self.phase, Phase::Ready) {
            return Err("the peer is not attached; its session keeps running".into());
        }
        let cwd = self.cwd.clone().ok_or_else(|| "the peer reported no working directory".to_string())?;
        let mut out = vec![];
        if let Some(sid) = self.session.take() {
            out.push(rpc::request(self.id(), "session/close", json!({ "sessionId": sid })));
        }
        let id = self.id();
        out.push(rpc::request(id, "session/new", json!({ "cwd": cwd, "mcpServers": [] })));
        self.turn = None;
        self.state = None;
        self.last = None;
        self.answered = None;
        self.cancelled_by = None;
        self.questions.clear();
        self.updates.clear();
        self.feed.reset();
        self.phase = Phase::Opening { id, load: false };
        Ok(out)
    }

    /// Answer open question `n` (1-based; may be omitted when only one is
    /// open) with `option`. With `session`, `n` counts in that session;
    /// without, in the peer-wide list `questions` returns.
    pub(crate) fn answer(
        &mut self,
        option: &str,
        n: Option<usize>,
        expect: Option<&str>,
        session: Option<&str>,
    ) -> Result<Vec<String>, String> {
        let which = match session {
            Some(sid) => Some((sid, self.lane(Some(sid))?.is_none())),
            None => None,
        };
        answer(&mut self.questions, &mut self.lanes, which, option, n, expect).map(|line| vec![line])
    }

    /// Every open permission question on the peer, the interactive
    /// session's first, each naming its session.
    pub(crate) fn questions(&self) -> Vec<Question> {
        let mut all = self.questions.list_for(self.session.as_deref());
        all.extend(self.lanes.questions());
        all
    }

    /// The peer's wake lanes, most recently changed first.
    pub(crate) fn lanes(&self) -> Vec<crate::view::Lane> {
        self.lanes.list()
    }

    #[cfg(test)]
    pub(crate) fn view(&self, peer: &str) -> SessionView {
        self.view_with_feed(peer, None)
    }

    pub(crate) fn view_with_feed(&self, peer: &str, feed: Option<FeedCursor>) -> SessionView {
        SessionView {
            peer: peer.into(),
            attached: !matches!(self.phase, Phase::Detached),
            session: self.session.clone(),
            cwd: self.cwd.clone(),
            turn: self.state.clone(),
            prompt: self.prompt.as_ref().map(|p| p.text.clone()),
            key: self.prompt.as_ref().map(|p| p.key.clone()),
            last: self.last.clone(),
            answered: self.answered.clone(),
            error: match &self.phase {
                Phase::Failed(e) => Some(e.clone()),
                _ => None,
            },
            transcript: view::transcript(self.updates.iter()),
            questions: self.questions.list(),
            wake: false,
            lanes: self.lanes.list(),
            feed: feed.map(|c| self.feed.slice(if c.epoch == 0 { None } else { Some(c) })),
            version: self.version.clone(),
            activity: self.working().then(|| self.feed.activity()).flatten(),
        }
    }

    /// The view of `session` (default: the interactive one). Opening a lane
    /// counts as a human looking at it: a failed ending stops asking for
    /// attention. When `feed` is `Some`, includes structured events after that
    /// cursor (pass `epoch: 0, seq: 0` for a full initial snapshot).
    pub(crate) fn inspect(
        &mut self,
        peer: &str,
        session: Option<&str>,
        feed: Option<FeedCursor>,
    ) -> Result<SessionView, String> {
        let Some(sid) = self.lane(session)? else {
            return Ok(self.view_with_feed(peer, feed));
        };
        self.lanes.inspect(&sid);
        let attached = !matches!(self.phase, Phase::Detached);
        self.lanes
            .view(peer, &sid, self.cwd.as_deref(), attached, feed, self.version.as_deref())
            .ok_or_else(|| format!("no session {sid}"))
    }

    /// `Some(lane)` if `session` names a wake lane, `None` for the
    /// interactive session; an id that is neither is refused.
    fn lane(&self, session: Option<&str>) -> Result<Option<String>, String> {
        match session {
            None => Ok(None),
            Some(sid) if self.session.as_deref() == Some(sid) => Ok(None),
            Some(sid) if self.lanes.has(sid) => Ok(Some(sid.to_string())),
            Some(sid) => Err(format!("no session {sid} on this peer; `construct hub sessions` lists them")),
        }
    }
}

/// Answer an open question with `option`. With `session`, `n` counts within
/// that session's questions (`main` is the interactive one); without it,
/// within the peer-wide list `construct hub status` shows: the interactive
/// session's questions, then each lane's in session order.
pub(crate) fn answer(
    main: &mut Questions,
    lanes: &mut Lanes,
    session: Option<(&str, bool)>,
    option: &str,
    n: Option<usize>,
    expect: Option<&str>,
) -> Result<String, String> {
    match session {
        Some((_, true)) => return main.answer(option, n, expect),
        Some((sid, false)) => {
            return lanes.questions_of(sid).ok_or_else(|| format!("no session {sid}"))?.answer(option, n, expect);
        }
        None => {}
    }
    let mut queues: Vec<&mut Questions> = std::iter::once(main).chain(lanes.queues()).collect();
    let total: usize = queues.iter().map(|q| q.len()).sum();
    let mut at = match (n, total) {
        (_, 0) => return Err("no question is open".into()),
        (None, 1) => 1,
        (None, k) => return Err(format!("{k} questions are open; say which (--question 1..{k})")),
        (Some(n), k) if (1..=k).contains(&n) => n,
        (Some(n), k) => return Err(format!("no question {n}; {k} open")),
    };
    for q in &mut queues {
        if at <= q.len() {
            return q.answer(option, Some(at), expect);
        }
        at -= q.len();
    }
    Err("no question is open".into())
}
