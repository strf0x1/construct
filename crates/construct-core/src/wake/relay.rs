//! `kind = "webhook"`: wakes a hub relays over the peer link (#420). The
//! hub receives and verifies the webhook; the peer only turns what arrives
//! into a wake event for its own trigger.
//!
//! The design choice: the source is fed by a channel the composition root
//! holds the other end of (`construct peer` forwards each `wake` envelope
//! into it), so `wake` knows nothing of the link. Every event is untrusted,
//! whatever the trigger says. The channel is bounded, so a hub that floods a
//! peer, or a peer with no webhook trigger, drops instead of queueing.

use super::{SessionPolicy, SourceCtx, WakeEvent, WakeSource, WakeTrust, now_ms};
use crate::config::WakeTriggerConfig;
use anyhow::Result;
use serde_json::Value;
use std::sync::Mutex;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

/// Relayed webhooks held for the bus at most; more are dropped.
pub const RELAY_DEPTH: usize = 64;

/// One relayed webhook.
#[derive(Debug, Clone)]
pub struct Delivery {
    /// The hub's id for it, used as the wake event's id.
    pub id: String,
    /// The `[[wakes]]` trigger it is for.
    pub trigger: String,
    pub summary: String,
    pub data: Value,
    /// The sender's delivery id, so the bus folds a resend into one.
    pub dedup_key: Option<String>,
}

/// The `webhook` source; [`RelaySource::channel`] makes it with its feeder.
pub struct RelaySource {
    rx: Mutex<Option<mpsc::Receiver<Delivery>>>,
}

impl RelaySource {
    /// The source and the sender `construct peer` feeds it through.
    pub fn channel() -> (mpsc::Sender<Delivery>, Self) {
        let (tx, rx) = mpsc::channel(RELAY_DEPTH);
        (tx, Self { rx: Mutex::new(Some(rx)) })
    }
}

impl WakeSource for RelaySource {
    fn kinds(&self) -> &[&str] {
        &["webhook"]
    }

    fn start(
        &self,
        triggers: &[WakeTriggerConfig],
        _ctx: &SourceCtx,
        tx: mpsc::UnboundedSender<WakeEvent>,
        mut cancel: watch::Receiver<bool>,
    ) -> Result<Vec<JoinHandle<()>>> {
        let taken = self.rx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
        let Some(mut rx) = taken else {
            anyhow::bail!("the webhook relay can be started once");
        };
        let triggers = triggers.to_vec();
        Ok(vec![tokio::spawn(async move {
            loop {
                let d = tokio::select! {
                    biased;
                    _ = cancel.changed() => if *cancel.borrow() { break } else { continue },
                    d = rx.recv() => match d { Some(d) => d, None => break },
                };
                let Some(cfg) = triggers.iter().find(|t| t.name == d.trigger) else {
                    eprintln!(
                        "construct: a webhook for wake trigger {:?} was dropped: no such webhook trigger",
                        d.trigger
                    );
                    continue;
                };
                let event = WakeEvent {
                    id: d.id,
                    source_kind: "webhook".into(),
                    source_name: cfg.name.clone(),
                    dedup_key: d.dedup_key,
                    occurred_at: now_ms(),
                    trust: WakeTrust::Untrusted,
                    summary: d.summary,
                    data: d.data,
                    trigger: cfg.name.clone(),
                    session: SessionPolicy::parse(&cfg.session, &cfg.name),
                    prompt: cfg.prompt.clone(),
                    learn: cfg.learn,
                    notes: Vec::new(),
                    looked: Vec::new(),
                };
                if tx.send(event).is_err() {
                    break;
                }
            }
        })])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Paths, SandboxConfig};

    #[tokio::test]
    async fn a_delivery_becomes_an_untrusted_event_for_its_trigger_and_an_unknown_one_is_dropped() {
        let (feed, src) = RelaySource::channel();
        let cfg = WakeTriggerConfig {
            name: "ci".into(),
            kind: "webhook".into(),
            untrusted: Some(true),
            prompt: Some("Look at the build.".into()),
            ..Default::default()
        };
        let ctx = SourceCtx {
            cwd: "/".into(),
            paths: Paths { home: "/nonexistent".into() },
            sandbox: SandboxConfig::default(),
            status: Default::default(),
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (_stop, cancel) = watch::channel(false);
        src.start(std::slice::from_ref(&cfg), &ctx, tx.clone(), cancel.clone()).unwrap();
        assert!(src.start(&[cfg], &ctx, tx, cancel).is_err(), "one feeder, one start");
        let d = |trigger: &str| Delivery {
            id: format!("h-{trigger}"),
            trigger: trigger.into(),
            summary: "webhook".into(),
            data: serde_json::json!({ "body": "x" }),
            dedup_key: Some("d1".into()),
        };
        feed.send(d("nope")).await.unwrap();
        feed.send(d("ci")).await.unwrap();
        let e = rx.recv().await.unwrap();
        assert_eq!((e.id.as_str(), e.trigger.as_str(), e.source_kind.as_str()), ("h-ci", "ci", "webhook"));
        assert!(e.trust.is_untrusted());
        assert_eq!((e.prompt.as_deref(), e.dedup_key.as_deref()), (Some("Look at the build."), Some("d1")));
    }
}
