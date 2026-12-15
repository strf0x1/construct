//! Wakes set for this session: each is a running source and a background job
//! that ends when the source fires.
//!
//! The design choice: an ephemeral wake is a chain of jobs, never a second
//! delivery path. The job registry already gives what such a wake promises:
//! it dies with the process, reaches the model only at a turn boundary and
//! exactly once, counts against the job limit, and is journaled. Each job
//! ends with the fired events (fenced by `wake::render`) and, while fires and
//! time are left, hands over to the next job, as a peer watch does. The
//! source keeps running across the hand-over, so nothing is replayed or
//! missed between fires.

mod fire;

use crate::spec::Plan;
use construct_core::config::Paths;
use construct_core::event::Events;
use construct_core::jobs::{self, Jobs, Kind, Run, Sink};
use construct_core::wake::{self, SourceCtx, WakeEvent, WakeSnapshot, WakeSources, WakeStatus};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

/// The session's wakes. Cheap to clone; every clone is the same registry.
#[derive(Clone, Default)]
pub struct Live(Arc<Mutex<Registry>>);

#[derive(Default)]
struct Registry {
    wakes: Vec<Wake>,
    next: u32,
}

struct Wake {
    id: String,
    plan: Plan,
    fires_left: u32,
    run_count: u64,
    every: Option<Duration>,
    next_fire: Option<Instant>,
    expires: Instant,
    /// The job waiting for the next fire; `None` while paused.
    job: Option<String>,
    /// Stops the source; `None` while paused.
    stop: Option<watch::Sender<bool>>,
    events: Option<Arc<tokio::sync::Mutex<mpsc::UnboundedReceiver<WakeEvent>>>>,
}

/// One wake as `list` shows it.
pub struct Row {
    pub id: String,
    pub what: String,
    pub fires_left: u32,
    pub left: Duration,
    pub job: Option<String>,
}

/// What a source needs to run and a job needs to report.
#[derive(Clone)]
pub struct Host {
    pub sources: WakeSources,
    pub source: SourceCtx,
    pub jobs: Jobs,
    pub sink: (Arc<dyn Sink>, Events),
    pub call_id: String,
}

impl Live {
    fn reg(&self) -> MutexGuard<'_, Registry> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn len(&self) -> usize {
        self.reg().wakes.len()
    }

    pub fn rows(&self) -> Vec<Row> {
        let now = Instant::now();
        self.reg()
            .wakes
            .iter()
            .map(|w| Row {
                id: w.id.clone(),
                what: crate::spec::describe(&w.plan.trigger),
                fires_left: w.fires_left,
                left: w.expires.saturating_duration_since(now),
                job: w.job.clone(),
            })
            .collect()
    }

    /// The next wake id, and the unique trigger name its source runs under
    /// (a log's cursor file is keyed by it, so a new wake never resumes an
    /// old one's place).
    pub fn reserve(&self) -> (String, String) {
        let mut reg = self.reg();
        reg.next += 1;
        let id = format!("w{}", reg.next);
        let name = format!("tool-{}-{}-{id}", std::process::id(), wake::now_ms());
        (id, name)
    }

    /// Start `plan`'s source and its first job. Returns the job's id.
    pub fn create(&self, host: &Host, id: String, plan: Plan) -> Result<String, String> {
        let expires = Instant::now() + plan.lasts;
        let fires_left = plan.fires;
        let every = match plan.trigger.kind.as_str() {
            "timer" | "command" => plan.trigger.every_duration().ok().flatten(),
            _ => None,
        };
        self.reg().wakes.push(Wake {
            id: id.clone(),
            plan,
            fires_left,
            run_count: 0,
            every,
            next_fire: None,
            expires,
            job: None,
            stop: None,
            events: None,
        });
        match self.arm(host, &id) {
            Ok(job) => Ok(job),
            Err(e) => {
                self.forget(&id);
                Err(e)
            }
        }
    }

    /// Start the source and the job that waits on it (create and resume).
    fn arm(&self, host: &Host, id: &str) -> Result<String, String> {
        let trigger = {
            let reg = self.reg();
            let w = reg.wakes.iter().find(|w| w.id == id).ok_or_else(|| unknown(&reg, id))?;
            w.plan.trigger.clone()
        };
        let (tx, rx) = mpsc::unbounded_channel();
        let (stop, stop_rx) = watch::channel(false);
        // The producers own the only senders: when they end, `recv` says so.
        host.sources
            .start_all(std::slice::from_ref(&trigger), &host.source, &tx, &stop_rx)
            .map_err(|e| format!("{e:#}"))?;
        drop(tx);
        {
            let mut reg = self.reg();
            let Some(w) = reg.wakes.iter_mut().find(|w| w.id == id) else {
                let _ = stop.send(true);
                return Err(format!("wake {id} was removed"));
            };
            w.stop = Some(stop);
            w.next_fire = w.every.map(|d| Instant::now() + d);
            w.events = Some(Arc::new(tokio::sync::Mutex::new(rx)));
        }
        self.next_job(host, id)
    }

    /// Start the job that waits for `id`'s next fire.
    fn next_job(&self, host: &Host, id: &str) -> Result<String, String> {
        let (label, left) = {
            let reg = self.reg();
            let w = reg.wakes.iter().find(|w| w.id == id).ok_or_else(|| unknown(&reg, id))?;
            (
                format!("wake {id} · {}", crate::spec::describe(&w.plan.trigger)),
                w.expires - Instant::now().min(w.expires),
            )
        };
        let (live, host2, wake_id) = (self.clone(), host.clone(), id.to_string());
        let started = host.jobs.start(jobs::Spec {
            kind: Kind::Wake,
            label,
            call_id: host.call_id.clone(),
            timeout: left.max(Duration::from_millis(1)),
            sink: host.sink.clone(),
            body: Box::new(move |run: Run| Box::pin(async move { live.wait(&host2, &wake_id, run).await })),
        });
        match started {
            Ok(job) => {
                if let Some(w) = self.reg().wakes.iter_mut().find(|w| w.id == id) {
                    w.job = Some(job.clone());
                }
                Ok(job)
            }
            Err(e) => {
                self.forget(id);
                Err(e)
            }
        }
    }

    /// Stop `id`'s source and job but keep it, for `resume`.
    pub fn pause(&self, jobs: &Jobs, id: &str) -> Result<(), String> {
        let (job, stop) = {
            let mut reg = self.reg();
            let Some(w) = reg.wakes.iter_mut().find(|w| w.id == id) else { return Err(unknown(&reg, id)) };
            if w.stop.is_none() {
                return Err(format!("wake {id} is already paused"));
            }
            w.events = None;
            w.next_fire = None;
            (w.job.take(), w.stop.take())
        };
        if let Some(j) = job {
            jobs.cancel(&j);
        }
        if let Some(s) = stop {
            let _ = s.send(true);
        }
        Ok(())
    }

    /// Start a paused wake again. Returns its new job.
    pub fn resume(&self, host: &Host, id: &str) -> Result<String, String> {
        {
            let reg = self.reg();
            let w = reg.wakes.iter().find(|w| w.id == id).ok_or_else(|| unknown(&reg, id))?;
            if w.stop.is_some() {
                return Err(format!("wake {id} is not paused"));
            }
            if w.expires <= Instant::now() {
                drop(reg);
                self.forget(id);
                return Err(format!("wake {id} ran out of time while paused; it is gone"));
            }
        }
        self.arm(host, id)
    }

    /// Remove `id`: its source stops and its job is cancelled, which never
    /// wakes the agent.
    pub fn remove(&self, jobs: &Jobs, id: &str) -> Result<(), String> {
        let job = {
            let reg = self.reg();
            let w = reg.wakes.iter().find(|w| w.id == id).ok_or_else(|| unknown(&reg, id))?;
            w.job.clone()
        };
        if let Some(j) = job {
            jobs.cancel(&j);
        }
        self.forget(id);
        Ok(())
    }

    /// Drop `id` from the registry and stop its source.
    fn forget(&self, id: &str) {
        let gone = {
            let mut reg = self.reg();
            let at = reg.wakes.iter().position(|w| w.id == id);
            at.map(|i| reg.wakes.remove(i))
        };
        if let Some(Wake { stop: Some(s), .. }) = gone {
            let _ = s.send(true);
        }
    }
}

/// The source context for wakes set in `cwd`: the home's sandbox settings,
/// the same ones `construct watch` runs `[[wakes]]` under.
pub fn source_ctx(cwd: &std::path::Path, paths: &Paths, sandbox: construct_core::config::SandboxConfig) -> SourceCtx {
    SourceCtx { cwd: cwd.to_path_buf(), paths: paths.clone(), sandbox, status: Default::default() }
}

impl WakeStatus for Live {
    fn snapshots(&self) -> Vec<WakeSnapshot> {
        let now = Instant::now();
        let wall = wake::now_ms();
        self.reg()
            .wakes
            .iter()
            .map(|w| WakeSnapshot {
                id: w.id.clone(),
                label: format!("{} {}", w.id, crate::spec::describe(&w.plan.trigger)),
                run_count: w.run_count,
                next_fire_at: w.next_fire.map(|t| {
                    let left = t.saturating_duration_since(now).as_millis() as u64;
                    wall.saturating_add(left)
                }),
                paused: w.stop.is_none(),
            })
            .collect()
    }
}

fn unknown(reg: &Registry, id: &str) -> String {
    let ids: Vec<&str> = reg.wakes.iter().map(|w| w.id.as_str()).collect();
    format!("no wake {id:?}; this session's wakes are {ids:?}")
}

/// `1h 5m`, `12m`, `40s`.
pub fn span(d: Duration) -> String {
    let s = d.as_secs();
    match (s / 3600, (s % 3600) / 60) {
        (0, 0) => format!("{s}s"),
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}
