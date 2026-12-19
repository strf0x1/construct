//! Wake runtime setup for an ACP peer session (`serve_with_wakes`, ADR 0079):
//! the bus, its sources, the socket and the shared status board.

use crate::config::{Config, Paths};
use crate::wake::{self, SourceCtx, WakeBatch, WakeBus, WakeSources};
use std::path::Path;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

pub(super) async fn start(
    cfg: &Config,
    paths: &Paths,
    wake_sources: WakeSources,
    cwd: &Path,
    wake_cancel: watch::Receiver<bool>,
    tasks: &mut Vec<JoinHandle<()>>,
) -> Option<mpsc::UnboundedReceiver<WakeBatch>> {
    if cfg.wakes.is_empty() {
        return None;
    }
    let filters = wake_sources.filters().to_vec();
    let board = wake::WakeBoard::new(&cfg.wakes);
    let watcher = wake::WatcherStatus::new(board.clone(), filters.clone());
    let bus = WakeBus::start_with_board(&cfg.wake, &cfg.wakes, filters, wake_cancel.clone(), board.clone());
    let ctx = SourceCtx { cwd: cwd.to_path_buf(), paths: paths.clone(), sandbox: cfg.sandbox.clone(), status: board };
    match wake_sources.start_all(&cfg.wakes, &ctx, &bus.ingress, &wake_cancel) {
        Ok(handles) => tasks.extend(handles),
        Err(e) => eprintln!("acp: failed to start wake sources: {e:#}"),
    }
    let triggers = wake::socket::Triggers::new(cfg.wakes.clone());
    match wake::socket::serve(paths, triggers, bus.ingress.clone(), watcher, None, wake_cancel).await {
        Ok(h) => tasks.push(h),
        Err(e) => eprintln!("acp: wake socket disabled: {e:#}"),
    }
    tasks.push(bus.task);
    Some(bus.batches)
}
