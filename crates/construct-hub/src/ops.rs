//! What the running hub does for each control-socket request (#360, #361,
//! #362).
//!
//! Each operation changes the registry under the hub's one lock, saves it,
//! and hands any effect on a live link (approve, deny, revoke, an ACP line
//! for the peer's agent) to that link's task as a `ToLink`. A model
//! override (#390) needs no message: the link reads it on each call. The design choice: approval exists only here, never
//! offline, because the SAS code a human compares lives only in an open link.

use crate::admit::Live;
use crate::control::{Request, Response};
use crate::invite::{self, InviteReply};
use crate::model;
use crate::remote::Remote;
use crate::state::{Shared, ToLink, now};
use anyhow::{Context, Result, bail};
use tokio::sync::watch;

impl Shared {
    /// Answer one request.
    pub(crate) fn handle(&mut self, req: Request, stop: &watch::Sender<bool>) -> Response {
        match req {
            Request::Status => Response::status(self.status()),
            Request::Stop => {
                let _ = stop.send(true);
                Response::ok()
            }
            Request::Invite { id, ttl_secs, url } => match self.invite(&id, ttl_secs, url) {
                Ok(reply) => Response::invite(reply),
                Err(e) => Response::error(format!("{e:#}")),
            },
            Request::Approve { id } => Response::of(self.approve(&id)),
            Request::Deny { id } => Response::of(self.deny(&id)),
            Request::Revoke { id } => Response::of(self.revoke(&id)),
            Request::Prompt { id, text } => self.acp(&id, |r| {
                let key = construct_peer::random_token(16).map_err(|e| e.to_string())?;
                r.prompt(text, key)
            }),
            Request::Cancel { id, session } => self.acp_in(&id, session.clone(), |r| r.cancel(session.as_deref())),
            Request::Model { id, model } => match self.set_model(&id, model) {
                Ok(()) => Response::status(self.status()),
                Err(e) => Response::error(e),
            },
            Request::Answer { id, option, question, title, session } => {
                let s = session.clone();
                self.acp_in(&id, session, |r| r.answer(&option, question, title.as_deref(), s.as_deref()))
            }
            Request::Session { id, session } => self.acp_in(&id, session, |_| Ok(vec![])),
            Request::Pair { secs } => {
                self.pairing_until = (secs > 0).then(|| now().saturating_add(secs));
                eprintln!("construct hub: pairing window {}", if secs > 0 { "open" } else { "closed" });
                Response::status(self.status())
            }
        }
    }

    /// Step `id`'s session with `f` and answer with its view.
    fn acp(&mut self, id: &str, f: impl FnOnce(&mut Remote) -> Result<Vec<String>, String>) -> Response {
        self.acp_in(id, None, f)
    }

    /// Step `id` with `f` and answer with the view of `session` (a wake
    /// lane, #418), or of its interactive session.
    fn acp_in(
        &mut self,
        id: &str,
        session: Option<String>,
        f: impl FnOnce(&mut Remote) -> Result<Vec<String>, String>,
    ) -> Response {
        if let Err(e) = self.drive(id, f) {
            return Response::error(e);
        }
        match self.remotes.get_mut(id).map(|r| r.inspect(id, session.as_deref())) {
            Some(Ok(v)) => Response::session(v),
            Some(Err(e)) => Response::error(e),
            None => Response::ok(),
        }
    }

    /// The live facts admission needs for `id`.
    pub(crate) fn live(&self, id: &str) -> Live {
        Live {
            pending: self.online.values().filter(|c| c.waiting.is_some()).count(),
            pending_key: self.online.get(id).and_then(|c| c.waiting.as_ref()).map(|w| w.key),
            pairing: self.pairing_until.is_some_and(|u| u > now()),
        }
    }

    fn invite(&mut self, id: &str, ttl_secs: u64, url: Option<String>) -> Result<InviteReply> {
        let now = now();
        let (token, inv) = invite::mint(ttl_secs, now)?;
        let expires = inv.expires;
        self.registry.invite(id, inv)?;
        self.save();
        eprintln!("construct hub: invited {id}");
        Ok(invite::reply(id, token, expires, url.unwrap_or_else(|| self.listen.clone()), self.key.clone()))
    }

    fn approve(&mut self, id: &str) -> Result<()> {
        let conn =
            self.online.get_mut(id).filter(|c| c.waiting.is_some()).context(format!("no join is waiting for {id}"))?;
        let waiting = conn.waiting.take().context("checked above")?;
        let _ = conn.tx.send(ToLink::Approved);
        self.registry.pin(id, waiting.key, now());
        self.save();
        Ok(())
    }

    fn deny(&mut self, id: &str) -> Result<()> {
        let conn =
            self.online.get_mut(id).filter(|c| c.waiting.is_some()).context(format!("no join is waiting for {id}"))?;
        conn.waiting = None;
        let _ = conn.tx.send(ToLink::Denied("denied at the hub".into()));
        Ok(())
    }

    /// Set or clear `id`'s model override; the link's next call uses it.
    fn set_model(&mut self, id: &str, model: Option<String>) -> Result<(), String> {
        let model = model.map(|m| model::check(self.upstream.cfg(), &m)).transpose()?;
        self.registry.set_model(id, model.clone()).map_err(|e| format!("{e:#}"))?;
        self.save();
        eprintln!("construct hub: {id}'s model {}", model.map_or_else(|| "cleared".into(), |m| format!("set to {m}")));
        Ok(())
    }

    fn revoke(&mut self, id: &str) -> Result<()> {
        let offered = self.online.get(id).and_then(|c| c.waiting.as_ref()).map(|w| w.key);
        if self.registry.get(id).is_none() && offered.is_none() {
            bail!("no peer {id}");
        }
        self.registry.revoke(id, offered)?;
        self.remotes.remove(id);
        self.save();
        if let Some(conn) = self.online.get_mut(id) {
            conn.waiting = None;
            let _ = conn.tx.send(ToLink::Revoked("revoked at the hub".into()));
        }
        Ok(())
    }
}
