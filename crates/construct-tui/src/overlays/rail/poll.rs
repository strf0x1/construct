//! The watcher status poller: asks `$CONSTRUCT_HOME/wake.sock` for its wake
//! and script counters once a second, off the UI thread, after the first
//! frame. Only changes (or a live countdown tick) are forwarded to the UI.

use super::Watched;
use construct_core::config::Paths;
use construct_core::wake::socket;
use std::time::Duration;
use tokio::sync::mpsc;

const EVERY: Duration = Duration::from_secs(1);

pub(crate) enum Msg {
    Watched(Option<Watched>),
}

pub(super) async fn run(paths: Paths, tx: mpsc::UnboundedSender<Msg>) {
    let mut last: Option<Option<Watched>> = None;
    loop {
        let got = socket::status(&paths).await.map(|(wakes, scripts)| Watched { wakes, scripts });
        let ticking = got
            .as_ref()
            .is_some_and(|w| w.wakes.iter().chain(&w.scripts).any(|s| !s.paused && s.next_fire_at.is_some()));
        let changed = last.as_ref() != Some(&got);
        if changed || ticking {
            last = Some(got.clone());
            if tx.send(Msg::Watched(got)).is_err() {
                return;
            }
        }
        tokio::time::sleep(EVERY).await;
    }
}
