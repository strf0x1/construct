//! What the running hub does for each control-socket request (#360, #361,
//! #362).
//!
//! Each operation changes the registry under the hub's one lock, saves it,
//! and hands any effect on a live link (approve, deny, revoke, an ACP line
//! for the peer's agent) to that link's task as a `ToLink`. A model
//! override (#390) needs no message: the link reads it on each call. A wake
//! script request (#421) goes to the link as a `ToLink::Script` with a
//! one-shot reply, and the control socket waits on that, not on the lock;
//! a peer that is not connected is refused, never queued. The design choice: approval exists only here, never
//! offline, because the SAS code a human compares lives only in an open link.

use crate::admit::Live;
use crate::control::{Reply, Request, Response, SecretAnswer};
use crate::invite::{self, InviteReply};
use crate::model;
use crate::remote::Remote;
use crate::state::{Shared, ToLink, now};
use crate::view::FeedCursor;
use anyhow::{Context, Result, bail};
use construct_peer::script::{self, Op};
use construct_peer::secret;
use std::time::Duration;
use tokio::sync::{oneshot, watch};

/// How long a wake script request waits for the peer's answer.
const SCRIPT_WAIT: Duration = Duration::from_secs(30);

impl Shared {
    /// Answer one request.
    pub(crate) fn handle(&mut self, req: Request, stop: &watch::Sender<bool>) -> Reply {
        let resp = match req {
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
            Request::Prompt { id, text, session } => {
                let s = session.clone();
                self.acp_in(&id, session, None, |r| {
                    let key = construct_peer::random_token(16).map_err(|e| e.to_string())?;
                    r.prompt_in(s.as_deref(), text, key)
                })
            }
            Request::Cancel { id, session, by } => {
                self.acp_in(&id, session.clone(), None, |r| r.cancel(session.as_deref(), by))
            }
            Request::New { id } => self.acp_in(&id, None, None, |r| r.restart()),
            Request::Model { id, model } => match self.set_model(&id, model) {
                Ok(()) => Response::status(self.status()),
                Err(e) => Response::error(e),
            },
            Request::Answer { id, option, question, title, session } => {
                let s = session.clone();
                self.acp_in(&id, session, None, |r| r.answer(&option, question, title.as_deref(), s.as_deref()))
            }
            Request::SecretAnswer { id, request, answer } => self.secret_answer(&id, request, answer),
            Request::Session { id, session, feed } => self.acp_in(&id, session, feed, |_| Ok(vec![])),
            Request::Pair { secs } => {
                self.pairing_until = (secs > 0).then(|| now().saturating_add(secs));
                eprintln!("construct hub: pairing window {}", if secs > 0 { "open" } else { "closed" });
                Response::status(self.status())
            }
            Request::ScriptPush { id, name, source, kind } => {
                return self.script(&id, Op::Push { kind, name, source });
            }
            Request::ScriptList { id, kind } => return self.script(&id, Op::List { kind }),
            Request::ScriptRemove { id, name, kind } => return self.script(&id, Op::Remove { name, kind }),
        };
        resp.into()
    }

    /// Hand `op` to connected peer `id`'s link and answer when the peer does.
    fn script(&mut self, id: &str, op: Op) -> Reply {
        let checked = match &op {
            Op::Push { source, .. } if source.len() > script::SOURCE_MAX => {
                Err(format!("the script is {} bytes, over the {}-byte limit", source.len(), script::SOURCE_MAX))
            }
            Op::Push { name, .. } | Op::Remove { name, .. } => script::check_name(name),
            Op::List { .. } => Ok(()),
        };
        if let Err(e) = checked {
            return Response::error(e).into();
        }
        if !self.pinned(id) {
            return Response::error(format!("no pinned peer {id}")).into();
        }
        let Some(conn) = self.online.get(id).filter(|c| c.waiting.is_none()) else {
            return Response::error(format!("{id} is not connected; scripts are pushed only to a running peer")).into();
        };
        let (tx, rx) = oneshot::channel();
        if conn.tx.send(ToLink::Script(op, tx)).is_err() {
            return Response::error(format!("{id} is not connected")).into();
        }
        let id = id.to_string();
        Reply::Later(Box::pin(async move {
            match tokio::time::timeout(SCRIPT_WAIT, rx).await {
                Ok(Ok(script::Reply { error: Some(e), .. })) => Response::error(format!("{id}: {e}")),
                Ok(Ok(r)) => Response::scripts(r.scripts),
                Ok(Err(_)) => Response::error(format!("the link to {id} ended before it answered")),
                Err(_) => Response::error(format!("{id} did not answer within {}s", SCRIPT_WAIT.as_secs())),
            }
        }))
    }

    /// Validate a pending sudo prompt and forward its one-shot answer to the
    /// peer's link. The password is never stored or included in an error.
    fn secret_answer(&mut self, id: &str, request: u64, answer: SecretAnswer) -> Response {
        let Some(pending) = self.secrets.get(id).filter(|p| p.request == request) else {
            return Response::error(format!("no sudo prompt {request} is waiting on {id}"));
        };
        let conn = pending.conn;
        let Some(link) = self.online.get(id).filter(|c| c.id == conn && c.waiting.is_none()) else {
            self.secrets.remove(id);
            return Response::error(format!("{id} is no longer connected; the sudo prompt was discarded"));
        };
        let reply = match answer {
            SecretAnswer::Secret { password } => secret::Reply::Secret { password },
            SecretAnswer::Deny => secret::Reply::Denied,
            SecretAnswer::Cancel => secret::Reply::Cancelled,
        };
        let msg = secret::Msg::Answer { id: request, reply };
        if link.tx.send(ToLink::Secret(msg)).is_err() {
            self.secrets.remove(id);
            return Response::error(format!("the link to {id} ended before the sudo prompt was answered"));
        }
        self.secrets.remove(id);
        Response::ok()
    }

    /// Step `id` with `f` and answer with the view of `session` (a wake
    /// lane, #418), or of its interactive session.
    fn acp_in(
        &mut self,
        id: &str,
        session: Option<String>,
        feed: Option<FeedCursor>,
        f: impl FnOnce(&mut Remote) -> Result<Vec<String>, String>,
    ) -> Response {
        if let Err(e) = self.drive(id, f) {
            return Response::error(e);
        }
        match self.remotes.get_mut(id).map(|r| r.inspect(id, session.as_deref(), feed)) {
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
        let url = url
            .or_else(|| self.listen.clone())
            .context("hub listener unavailable; wait for it to bind or give --url")?;
        let now = now();
        let (token, inv) = invite::mint(ttl_secs, now)?;
        let expires = inv.expires;
        self.registry.invite(id, inv)?;
        self.save();
        eprintln!("construct hub: invited {id}");
        Ok(invite::reply(id, token, expires, url, self.key.clone()))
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
        self.llm_mode.remove(id);
        self.save();
        if let Some(conn) = self.online.get_mut(id) {
            conn.waiting = None;
            let _ = conn.tx.send(ToLink::Revoked("revoked at the hub".into()));
        }
        Ok(())
    }
}
