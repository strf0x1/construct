//! The tools a wake script may call (#435, ADR 0079): `ctx.tools` on the
//! wake role, on the same bridge and `host::serve_on` as tool scripts and
//! code mode, over a catalog of its own.
//!
//! The design choices: only engine tools whose `readonly()` is true are
//! callable (`read`, `grep`, `glob`; never the shell, which can change
//! anything, nor a tool crate's, which may reach the network); they run in
//! the watch process's own working directory and sandbox, since a filter
//! decides before any lane or session exists; and nobody can be asked, so a
//! call that would need a permission is refused, never queued. Each run has
//! `CALLS_MAX` calls and `TIME` of tool time, held off the script's clock.

use super::host;
use super::{Host, serve_on};
use construct_core::config::{Config, Paths};
use construct_core::event::payload::ChildTool;
use construct_core::tools::{Call, Catalog, Ctx, program_definition};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

/// The most tools one wake script may call on one event: the bus can fire
/// often, and a filter is a glance, not a job.
pub const CALLS_MAX: usize = 4;
/// The most tool time one script may spend on one event, before its calls
/// are cancelled and the script is stopped.
pub const TIME: Duration = Duration::from_secs(5);

/// The read-only tools wake scripts call, and what they run with. Cheap to
/// clone.
#[derive(Clone)]
pub struct WakeTools {
    inner: Arc<Inner>,
}

struct Inner {
    catalog: Catalog,
    callable: Vec<(String, Value)>,
    ctx: Ctx,
    /// Set when a run's tool time is up; cleared before the next.
    cancel: watch::Sender<bool>,
}

impl WakeTools {
    /// The engine's read-only tools from `cfg`'s `[tools]`, run in `cwd`
    /// under `cfg`'s `[sandbox]`, with no one to ask.
    pub fn new(cfg: &Config, paths: &Paths, cwd: PathBuf) -> anyhow::Result<Self> {
        let catalog = Catalog::build(&cfg.tools, None)?;
        let callable = catalog
            .names()
            .into_iter()
            .filter_map(|n| catalog.get(&n))
            .filter(|t| t.readonly() && host::reachable(t.as_ref(), ""))
            .map(|t| (t.name().to_string(), program_definition(t.as_ref())))
            .collect();
        let (cancel, rx) = watch::channel(false);
        let policy = construct_core::sandbox::Policy::new(&cfg.sandbox, &cwd, paths);
        let memory = construct_core::memory::Store::new(paths, &cfg.memory);
        let ctx = Ctx::new(cwd, paths.clone(), memory, rx, policy);
        Ok(Self { inner: Arc::new(Inner { catalog, callable, ctx, cancel }) })
    }

    /// The names a wake script may call.
    pub fn names(&self) -> Vec<String> {
        self.inner.callable.iter().map(|(n, _)| n.clone()).collect()
    }

    /// Run `job` (one script on one event) with these tools: what it
    /// returned, and a row for each call it made, with `parent` as the parent.
    pub(crate) async fn serve<R: Send + 'static>(
        &self,
        parent: &str,
        job: impl FnOnce(Host) -> Result<R, String> + Send + 'static,
    ) -> (Result<R, String>, Vec<ChildTool>) {
        let me = &self.inner;
        me.cancel.send_replace(false);
        let call = Call::detached(parent);
        let run = serve_on(Some(&me.catalog), me.callable.clone(), &me.ctx, &call, CALLS_MAX, job);
        tokio::pin!(run);
        tokio::select! {
            out = &mut run => out,
            () = tokio::time::sleep(TIME) => {
                me.cancel.send_replace(true);
                let (_, rows) = run.await;
                (Err(format!("its tool calls ran past {}s", TIME.as_secs())), rows)
            }
        }
    }
}
