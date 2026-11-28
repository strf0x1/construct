//! Which of a peer's sessions an operation acts on (#418): the interactive
//! session `Remote` drives, or one of its wake lanes.
//!
//! The design choice: leaving the session out means the interactive one,
//! as before lanes existed, except for the peer-wide question list, which
//! counts the interactive session's questions first so its numbering never
//! moves when a wake asks something.

use super::{Phase, Remote, lanes};
use crate::view::{Answered, Question, SessionView};
use construct_core::acp::rpc;
use serde_json::json;

impl Remote {
    /// Cancel the running turn in `session` (default: the interactive one).
    /// A prompt waiting on its first session cannot have reached the peer
    /// yet, so it is dropped here and answered as cancelled (#366).
    pub(crate) fn cancel(&mut self, session: Option<&str>) -> Result<Vec<String>, String> {
        if let Some(sid) = self.lane(session)? {
            return match self.phase {
                Phase::Ready | Phase::Opening { .. } => {
                    Ok(vec![rpc::notification("session/cancel", json!({ "sessionId": sid }))])
                }
                _ => Err("the peer is not attached; its turn keeps running".into()),
            };
        }
        if matches!(self.phase, Phase::Opening { load: false, .. })
            && let Some(p) = self.prompt.take()
        {
            let stop = "cancelled".to_string();
            self.answered = Some(Answered { key: p.key, stop: stop.clone(), turn: self.turn, reply: String::new() });
            self.last = Some(stop);
            return Ok(vec![]);
        }
        match (&self.phase, &self.session) {
            (Phase::Ready, Some(sid)) => Ok(vec![rpc::notification("session/cancel", json!({ "sessionId": sid }))]),
            (Phase::Ready, None) => Err("no session yet".into()),
            _ => Err("the peer is not attached; its turn keeps running".into()),
        }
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
        lanes::answer(&mut self.questions, &mut self.lanes, which, option, n, expect).map(|line| vec![line])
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

    /// The view of `session` (default: the interactive one). Opening a lane
    /// counts as a human looking at it: a failed ending stops asking for
    /// attention.
    pub(crate) fn inspect(&mut self, peer: &str, session: Option<&str>) -> Result<SessionView, String> {
        let Some(sid) = self.lane(session)? else { return Ok(self.view(peer)) };
        self.lanes.inspect(&sid);
        let attached = !matches!(self.phase, Phase::Detached);
        self.lanes.view(peer, &sid, self.cwd.as_deref(), attached).ok_or_else(|| format!("no session {sid}"))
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
