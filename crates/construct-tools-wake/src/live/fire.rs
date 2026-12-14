//! One fire of a wake: the body of each job in a wake's chain.
//!
//! The design choice: a job ends on the first event, or on the end of the
//! wake's time, or on a cancel, and a fire with fires and time left starts
//! the next job before this one ends, so the wake is never without one. A
//! source that stops because a remove or pause stopped it is a cancel, never
//! a failure: only a cancel is silent.

use super::{Host, Live, Wake, span};
use construct_core::jobs::{Finish, Run, Status};
use construct_core::wake;
use tokio::sync::watch;
use tokio::time::Instant;

/// Events one fire carries at most; the rest wait for the next fire.
const BATCH_MAX: usize = 10;

impl Live {
    /// A job's body: wait for a fire, the end of the wake's time, or a cancel.
    pub(super) async fn wait(&self, host: &Host, id: &str, mut run: Run) -> Finish {
        let (events, expires) = {
            let reg = self.reg();
            match reg.wakes.iter().find(|w| w.id == id) {
                Some(Wake { events: Some(e), expires, .. }) => (e.clone(), *expires),
                _ => return Finish { status: Status::Cancelled, exit: None, note: String::new() },
            }
        };
        let mut rx = events.lock().await;
        let first = tokio::select! {
            ev = rx.recv() => ev,
            () = tokio::time::sleep_until(expires) => {
                self.forget(id);
                return finish(Status::Timeout, format!("[wake {id} ran out of time without firing again; it is gone]"));
            }
            _ = wait_cancel(&mut run.cancel) => return self.cancelled(id),
        };
        let Some(first) = first else {
            // A remove or pause stops the source too, and its end can win the
            // race with the cancel: that is still a cancel, which wakes nobody.
            if *run.cancel.borrow() || !self.reg().wakes.iter().any(|w| w.id == id && w.stop.is_some()) {
                return self.cancelled(id);
            }
            self.forget(id);
            return finish(Status::Failed, format!("[wake {id}'s source stopped; the wake is gone]"));
        };
        let mut batch = vec![first];
        while batch.len() < BATCH_MAX {
            match rx.try_recv() {
                Ok(ev) => batch.push(ev),
                Err(_) => break,
            }
        }
        drop(rx);
        run.tail.push(wake::render(&batch).as_bytes());
        let left = {
            let mut reg = self.reg();
            reg.wakes.iter_mut().find(|w| w.id == id).map(|w| {
                w.fires_left = w.fires_left.saturating_sub(1);
                w.run_count = w.run_count.saturating_add(1);
                w.next_fire = w.every.map(|d| Instant::now() + d);
                w.job = None;
                (w.fires_left, w.expires.saturating_duration_since(Instant::now()))
            })
        };
        let note = match left {
            Some((fires, time)) if fires > 0 && !time.is_zero() => match self.next_job(host, id) {
                Ok(job) => format!(
                    "[wake {id} is still set as job {job}: {fires} more fire{} within {}; the wake tool's remove stops it]",
                    if fires == 1 { "" } else { "s" },
                    span(time)
                ),
                Err(e) => format!("[wake {id} could not keep watching ({e}); it is gone]"),
            },
            Some(_) => {
                self.forget(id);
                format!("[that was wake {id}'s last fire; it is gone]")
            }
            None => String::new(),
        };
        finish(Status::Completed, note)
    }

    /// A job cancelled: a pause keeps the wake, a remove or `job cancel` ends it.
    fn cancelled(&self, id: &str) -> Finish {
        let paused = self.reg().wakes.iter().any(|w| w.id == id && w.stop.is_none());
        if !paused {
            self.forget(id);
        }
        finish(Status::Cancelled, String::new())
    }
}

fn finish(status: Status, note: String) -> Finish {
    Finish { status, exit: None, note }
}

async fn wait_cancel(rx: &mut watch::Receiver<bool>) {
    while !*rx.borrow() {
        if rx.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}
