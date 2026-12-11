//! A peer's wake lanes as the hub holds them (#418, ADR 0079): sessions the
//! peer started on its own, beside the one interactive session `remote.rs`
//! drives.
//!
//! The design choice: the hub learns a lane only from the peer's turn
//! reports, which the peer already sends for every live session, and then
//! `session/load`s it like any client would, so its transcript and permission
//! questions arrive the usual way and nothing new crosses the ACP contract.
//! A lane is loaded again whenever it is not loaded on this attachment or
//! wakes from idle (the peer may have evicted and rehydrated it, ADR 0079).
//! Lanes are not persisted: a reattach hears every live one again.

use super::feed::Feed;
use crate::questions::Questions;
use crate::view::{self, FeedCursor, Lane as LaneView, Question, SessionView};
use construct_core::acp::{map, rpc};
use construct_core::event::Event;
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};

/// Most lanes kept per peer; the least recently changed quiet one drops.
const MAX_LANES: usize = 16;
/// Most transcript updates kept per lane.
const MAX_UPDATES: usize = 1024;

#[derive(Debug, Clone, PartialEq)]
enum Load {
    /// Not loaded on this attachment.
    No,
    Loading(u64),
    Yes,
    Failed(String),
}

struct Lane {
    /// The last turn report: `{sessionId, turn, state, stopReason?}`.
    turn: Value,
    load: Load,
    updates: VecDeque<Value>,
    feed: Feed,
    /// In-flight interactive prompt sent into this lane (`(rpc_id, text)`).
    prompt: Option<(u64, String)>,
    questions: Questions,
    /// The turn whose ending a human has looked at (`inspect`).
    seen: Option<u64>,
    /// When it last changed, in reports received; for pruning.
    touched: u64,
}

impl Lane {
    fn number(&self) -> u64 {
        self.turn["turn"].as_u64().unwrap_or(0)
    }

    fn attention(&self) -> Option<&'static str> {
        let failed = matches!(self.turn["stopReason"].as_str(), Some("error" | "max_turn_requests"));
        if self.questions.len() > 0 || self.turn["state"] == "waiting" {
            Some("permission")
        } else if failed && self.turn["state"] == "idle" && self.seen != Some(self.number()) {
            Some("error")
        } else {
            None
        }
    }
}

/// Every wake lane of one peer, by session id.
#[derive(Default)]
pub(crate) struct Lanes {
    lanes: BTreeMap<String, Lane>,
    clock: u64,
}

impl Lanes {
    /// A notification for a session other than the interactive one: a turn
    /// report (which may reveal a new lane) or a transcript update. Returns
    /// the `session/load` to send, if the lane needs one; `next` hands out
    /// request ids.
    pub(crate) fn notify(
        &mut self,
        method: &str,
        params: Value,
        cwd: Option<&str>,
        next: impl FnOnce() -> u64,
    ) -> Option<String> {
        let sid = params["sessionId"].as_str()?.to_string();
        if method == "session/update" {
            if let Some(l) = self.lanes.get_mut(&sid) {
                let u = params["update"].clone();
                l.feed.push_update(&u);
                view::keep(&mut l.updates, u, MAX_UPDATES);
            }
            return None;
        }
        if matches!(method, map::EVENT_METHOD | map::LEGACY_EVENT_METHOD) {
            if let Some(l) = self.lanes.get_mut(&sid)
                && let Ok(ev) = serde_json::from_value::<Event>(params["event"].clone())
            {
                for u in l.feed.push_event(ev) {
                    view::keep(&mut l.updates, u, MAX_UPDATES);
                }
            }
            return None;
        }
        if method != map::TURN_METHOD && method != map::LEGACY_TURN_METHOD {
            return None;
        }
        self.clock += 1;
        if !self.lanes.contains_key(&sid) {
            self.prune();
        }
        let lane = self.lanes.entry(sid.clone()).or_insert_with(|| Lane {
            turn: Value::Null,
            load: Load::No,
            updates: VecDeque::new(),
            feed: Feed::default(),
            prompt: None,
            questions: Questions::default(),
            seen: None,
            touched: 0,
        });
        let woke = lane.turn["state"] == "idle" && params["state"] != "idle";
        if params["state"] == "idle" {
            lane.questions.clear();
            lane.feed.clear_activity();
        }
        (lane.turn, lane.touched) = (params, self.clock);
        let stale = matches!(lane.load, Load::No) || (woke && !matches!(lane.load, Load::Loading(_)));
        let cwd = cwd.filter(|_| stale)?;
        let id = next();
        lane.load = Load::Loading(id);
        lane.updates.clear();
        lane.feed.reset();
        Some(rpc::request(id, "session/load", json!({ "sessionId": sid, "cwd": cwd, "mcpServers": [] })))
    }

    /// A permission question; `false` if no lane has that session.
    pub(crate) fn ask(&mut self, wire: &Value, params: &Value) -> bool {
        let Some(l) = params["sessionId"].as_str().and_then(|s| self.lanes.get_mut(s)) else { return false };
        l.questions.push(wire.clone(), params.clone());
        true
    }

    /// The answer to a lane's `session/load` or `session/prompt`; `false` if `id` was not one.
    pub(crate) fn loaded(&mut self, id: Option<u64>, result: &Result<Value, rpc::RpcError>) -> bool {
        let Some(id) = id else { return false };
        if let Some(l) = self.lanes.values_mut().find(|l| l.prompt.as_ref().is_some_and(|(p, _)| *p == id)) {
            l.prompt = None;
            if let Err(e) = result {
                l.feed.push_event(Event::Error { message: e.message.clone() });
            }
            return true;
        }
        let Some(sid) = self.lanes.iter().find(|(_, l)| l.load == Load::Loading(id)).map(|(s, _)| s.clone()) else {
            return false;
        };
        let Some(lane) = self.lanes.get_mut(&sid) else { return false };
        match result {
            Ok(v) => {
                let turn = &v["_meta"][map::META_KEY]["turn"];
                if turn.is_object() {
                    lane.turn = turn.clone();
                }
                lane.load = Load::Yes;
            }
            // Already loaded here: the peer kept it live, and so did we.
            Err(e) if e.code == rpc::INVALID_PARAMS && e.message.contains("already loaded") => lane.load = Load::Yes,
            Err(e) if e.code == rpc::NOT_FOUND => {
                self.lanes.remove(&sid);
            }
            Err(e) => lane.load = Load::Failed(format!("session/load: {}", e.message)),
        }
        true
    }

    /// Send a prompt into wake lane `sid`.
    pub(crate) fn prompt(&mut self, sid: &str, text: String, key: String, id: u64) -> Result<String, String> {
        let l = self.lanes.get_mut(sid).ok_or_else(|| format!("no wake lane {sid}"))?;
        if l.load != Load::Yes {
            return Err(format!("wake lane {sid} is not loaded on this connection"));
        }
        if let Some((_, p)) = &l.prompt {
            return Err(format!("a prompt is still running on {sid} ({p:?}); cancel it or wait"));
        }
        let meta = json!({ map::META_KEY: { map::IDEMPOTENCY_KEY: key } });
        let blocks = json!([{ "type": "text", "text": text }]);
        view::show_prompt(&mut l.updates, &text, MAX_UPDATES);
        l.feed.show_prompt(&text);
        l.prompt = Some((id, text));
        Ok(rpc::request(id, "session/prompt", json!({ "sessionId": sid, "prompt": blocks, "_meta": meta })))
    }

    /// The link dropped: nothing is loaded any more and question ids died.
    pub(crate) fn detach(&mut self) {
        for l in self.lanes.values_mut() {
            l.load = Load::No;
            l.prompt = None;
            l.questions.clear();
        }
    }

    pub(crate) fn has(&self, sid: &str) -> bool {
        self.lanes.contains_key(sid)
    }

    /// Lanes for listing, most recently changed first.
    pub(crate) fn list(&self) -> Vec<LaneView> {
        let mut lanes: Vec<(&String, &Lane)> = self.lanes.iter().collect();
        lanes.sort_by_key(|(_, l)| std::cmp::Reverse(l.touched));
        lanes
            .into_iter()
            .map(|(sid, l)| LaneView {
                session: sid.clone(),
                state: l.turn["state"].as_str().unwrap_or("unknown").to_string(),
                turn: l.number(),
                stop: l.turn["stopReason"].as_str().map(str::to_string),
                attention: l.attention().map(str::to_string),
                questions: l.questions.len(),
            })
            .collect()
    }

    /// Every lane's open questions, in session order (the order `answer`
    /// counts them in after the interactive session's).
    pub(crate) fn questions(&self) -> Vec<Question> {
        self.lanes.iter().flat_map(|(sid, l)| l.questions.list_for(Some(sid))).collect()
    }

    /// The questions lists to answer from, interactive first (see `answer`).
    pub(crate) fn queues(&mut self) -> impl Iterator<Item = &mut Questions> {
        self.lanes.values_mut().map(|l| &mut l.questions)
    }

    pub(crate) fn questions_of(&mut self, sid: &str) -> Option<&mut Questions> {
        self.lanes.get_mut(sid).map(|l| &mut l.questions)
    }

    /// A human opened the lane: its failed ending has been seen.
    pub(crate) fn inspect(&mut self, sid: &str) {
        if let Some(l) = self.lanes.get_mut(sid) {
            l.seen = Some(l.number());
        }
    }

    /// The lane as `construct hub session --session` shows it; `attached`
    /// is whether the peer's link is.
    pub(crate) fn view(
        &self,
        peer: &str,
        sid: &str,
        cwd: Option<&str>,
        attached: bool,
        feed: Option<FeedCursor>,
        version: Option<&str>,
    ) -> Option<SessionView> {
        let l = self.lanes.get(sid)?;
        let working = l.prompt.is_some() || l.turn["state"] == "working";
        Some(SessionView {
            peer: peer.into(),
            attached: attached && l.load == Load::Yes,
            session: Some(sid.into()),
            cwd: cwd.map(str::to_string),
            turn: Some(l.turn.clone()).filter(|t| !t.is_null()),
            prompt: l.prompt.as_ref().map(|(_, p)| p.clone()),
            key: None,
            last: l.turn["stopReason"].as_str().map(str::to_string),
            answered: None,
            error: match &l.load {
                Load::Failed(e) => Some(e.clone()),
                _ => None,
            },
            transcript: view::transcript(l.updates.iter()),
            questions: l.questions.list_for(Some(sid)),
            wake: true,
            lanes: vec![],
            feed: feed.map(|c| l.feed.slice(if c.epoch == 0 { None } else { Some(c) })),
            version: version.map(str::to_string),
            activity: working.then(|| l.feed.activity()).flatten(),
        })
    }

    /// Room for one more: drop the least recently changed lane that asks
    /// nothing of a human, else the least recently changed one.
    fn prune(&mut self) {
        if self.lanes.len() < MAX_LANES {
            return;
        }
        let pick = |quiet: bool| {
            self.lanes
                .iter()
                .filter(|(_, l)| !quiet || l.attention().is_none())
                .min_by_key(|(_, l)| l.touched)
                .map(|(sid, _)| sid.clone())
        };
        if let Some(sid) = pick(true).or_else(|| pick(false)) {
            self.lanes.remove(&sid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::select;
    use super::*;

    fn turn(sid: &str, n: u64, state: &str, stop: Option<&str>) -> Value {
        let mut v = json!({ "sessionId": sid, "turn": n, "state": state });
        if let Some(s) = stop {
            v["stopReason"] = json!(s);
        }
        v
    }

    fn parse(line: &str) -> Value {
        serde_json::from_str(line).unwrap()
    }

    #[test]
    fn a_reported_session_is_loaded_once_and_again_when_it_wakes_from_idle() {
        let mut l = Lanes::default();
        let mut ids = 10..;
        let mut next = || ids.next().unwrap();
        let load = l.notify(map::TURN_METHOD, turn("w1", 1, "working", None), Some("/w"), &mut next).unwrap();
        assert_eq!(parse(&load)["params"], json!({ "sessionId": "w1", "cwd": "/w", "mcpServers": [] }));
        assert!(l.notify(map::TURN_METHOD, turn("w1", 1, "working", None), Some("/w"), &mut next).is_none());
        assert!(l.loaded(Some(10), &Ok(json!({}))));
        let chunk = json!({ "sessionUpdate": "agent_message_chunk", "content": { "text": "checked" } });
        l.notify("session/update", json!({ "sessionId": "w1", "update": chunk }), Some("/w"), &mut next);
        assert!(l.notify(map::TURN_METHOD, turn("w1", 1, "idle", Some("end_turn")), Some("/w"), &mut next).is_none());
        assert_eq!(l.view("pc", "w1", Some("/w"), true, None, None).unwrap().transcript, "checked");
        // Waking from idle reloads: the peer may have evicted it meanwhile.
        let again = l.notify(map::TURN_METHOD, turn("w1", 2, "working", None), Some("/w"), &mut next).unwrap();
        let id = parse(&again)["id"].as_u64();
        let busy = rpc::RpcError {
            code: rpc::INVALID_PARAMS,
            message: "session w1 is already loaded on this connection".into(),
        };
        assert!(l.loaded(id, &Err(busy)));
        assert!(l.view("pc", "w1", Some("/w"), true, None, None).unwrap().attached);
        l.detach();
        assert!(
            l.notify(map::TURN_METHOD, turn("w1", 2, "working", None), Some("/w"), &mut next).is_some(),
            "reattached: load again"
        );
    }

    #[test]
    fn attention_is_a_waiting_question_or_an_unseen_failure() {
        let mut l = Lanes::default();
        l.notify(map::TURN_METHOD, turn("w1", 1, "waiting", None), Some("/w"), || 1);
        let ask =
            json!({ "sessionId": "w1", "toolCall": { "title": "read /etc" }, "options": [{ "optionId": "once" }] });
        assert!(l.ask(&json!(7), &ask));
        assert!(!l.ask(&json!(8), &json!({ "sessionId": "other" })));
        assert_eq!((l.list()[0].attention.as_deref(), l.list()[0].questions), (Some("permission"), 1));
        assert_eq!(l.questions()[0].session.as_deref(), Some("w1"));
        l.notify(map::TURN_METHOD, turn("w1", 1, "idle", Some("error")), Some("/w"), || 1);
        assert_eq!(l.list()[0].attention.as_deref(), Some("error"), "an idle turn asks nothing more");
        l.inspect("w1");
        assert_eq!(l.list()[0].attention, None, "seen");
    }

    #[test]
    fn the_peer_wide_list_counts_interactive_questions_first() {
        let mut main = Questions::default();
        let opts = json!([{ "optionId": "once" }]);
        main.push(json!(1), json!({ "sessionId": "m", "toolCall": { "title": "main q" }, "options": opts }));
        let mut l = Lanes::default();
        l.notify(map::TURN_METHOD, turn("w1", 1, "waiting", None), Some("/w"), || 5);
        l.ask(&json!(2), &json!({ "sessionId": "w1", "toolCall": { "title": "wake q" }, "options": opts }));
        assert!(select::answer(&mut main, &mut l, None, "once", None, None).unwrap_err().contains("2 questions"));
        let line = select::answer(&mut main, &mut l, None, "once", Some(2), Some("wake q")).unwrap();
        assert_eq!(parse(&line)["id"], 2);
        assert_eq!(main.len(), 1, "the interactive question is still open");
        assert!(select::answer(&mut main, &mut l, Some(("w1", false)), "once", None, None).is_err(), "none left there");
        assert_eq!(parse(&select::answer(&mut main, &mut l, Some(("m", true)), "once", None, None).unwrap())["id"], 1);
    }

    #[test]
    fn quiet_lanes_make_room_first() {
        let mut l = Lanes::default();
        l.notify(map::TURN_METHOD, turn("asks", 1, "waiting", None), Some("/w"), || 1);
        for i in 0..MAX_LANES {
            l.notify(map::TURN_METHOD, turn(&format!("q{i:02}"), 1, "idle", None), Some("/w"), || 1);
        }
        assert_eq!(l.list().len(), MAX_LANES);
        assert!(l.has("asks") && !l.has("q00"), "the oldest quiet lane went, not the one waiting");
    }
}
