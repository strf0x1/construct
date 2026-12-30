//! Shared test helpers: the scripted endpoint harness (`Env`), and a fake Deck
//! boundary endpoint for the boundary tests.
//!
//! Every e2e test gets a fresh home and its own scripted model, and reads back
//! what the harness sent.

pub mod boundary;

use construct_dev::serve;
use serde_json::Value;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output};
use std::sync::Once;

/// A spawned long-lived child (hub or peer) with a parent-death lifeline
/// (#449): the write end is held here, so the child exits gracefully when
/// this test process dies — including on `SIGKILL`, where no cleanup runs.
/// Derefs to its [`Child`]; call [`Spawned::drop_lifeline`] to simulate the
/// owner dying while the test still waits on the child.
pub struct Spawned {
    pub child: Child,
    lifeline: Option<construct_core::lifeline::Lifeline>,
}

impl Spawned {
    /// Attach a lifeline to `cmd` and spawn it.
    pub fn spawn(mut cmd: Command) -> Self {
        let lifeline = construct_core::lifeline::attach(&mut cmd).unwrap();
        Self { child: cmd.spawn().unwrap(), lifeline: Some(lifeline) }
    }

    /// Drop the lifeline write end: the child sees EOF and shuts down.
    pub fn drop_lifeline(&mut self) {
        self.lifeline.take();
    }
}

impl Deref for Spawned {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.child
    }
}

impl DerefMut for Spawned {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.child
    }
}

/// The workspace root: this crate lives at `crates/construct-dev`.
pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().to_path_buf()
}

/// A timing limit in ms, doubled under `CONSTRUCT_E2E_SLOW=1` (set in CI);
/// see [`construct_dev::limits::slow`], the one definition.
pub fn budget(ms: u64) -> u64 {
    construct_dev::limits::slow(ms)
}

/// Whether `pid` is a live `sleep 300`, the process these tests start and
/// expect the sandbox to stop. Read with `ps`, which works on Linux and macOS.
pub fn is_sleep_300(pid: &str) -> bool {
    Command::new("ps")
        .args(["-o", "command=", "-p", pid.trim()])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "sleep 300")
}

/// `setsid` on Linux, where the sandbox sweeps a process that left the group.
/// macOS has no `setsid` and no way to sweep one (#9).
pub const SETSID: &str = if cfg!(target_os = "linux") { "setsid " } else { "" };

pub fn construct() -> PathBuf {
    static BUILD: Once = Once::new();
    BUILD.call_once(|| {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let ok = Command::new(cargo).args(["build", "-q", "-p", "construct"]).current_dir(root()).status().unwrap();
        assert!(ok.success(), "building construct failed");
    });
    root().join("target/debug/construct")
}

pub fn dev_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_construct-dev"))
}

pub struct Env {
    pub dir: PathBuf,
    pub home: PathBuf,
    pub work: PathBuf,
    pub port: u16,
    _rt: tokio::runtime::Runtime,
}

/// One journal row as stored, payload parsed.
#[derive(Debug, Clone)]
pub struct Row {
    pub seq: i64,
    pub session: String,
    pub ty: String,
    pub v: i64,
    pub at_ms: i64,
    pub payload: Value,
}

impl Env {
    /// Where `Env::new(name, ..)` puts its files, for paths a script needs up front.
    pub fn dir_for(name: &str) -> PathBuf {
        // Resolved: on macOS the temp dir is under the /var -> /private/var link,
        // and construct keys its journal by the real working directory.
        let tmp = std::env::temp_dir();
        tmp.canonicalize().unwrap_or(tmp).join(format!("construct-e2e-{name}-{}", std::process::id()))
    }

    pub fn new(name: &str, steps: Value) -> Self {
        Self::with_window(name, steps, None)
    }

    /// An `Env` whose model has a `window`-token context (see `serve::Config::window`).
    pub fn with_window(name: &str, steps: Value, window: Option<u64>) -> Self {
        Self::with_window_bytes(name, steps, window, 4.0)
    }

    /// Like `with_window`, for a model whose prompt tokens are denser than
    /// four bytes each: the scripted provider counts `bytes / bytes_per_token`.
    pub fn with_window_bytes(name: &str, steps: Value, window: Option<u64>, bytes_per_token: f64) -> Self {
        let dir = Self::dir_for(name);
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let cfg = serve::Config {
            script: serde_json::from_value(steps["steps"].clone()).unwrap(),
            repeat_call: None,
            side: serde_json::from_value(steps["side"].clone()).unwrap_or_default(),
            upstream: None,
            key: None,
            log: Some(dir.join("log.jsonl")),
            dump_dir: Some(dir.join("dump")),
            chunk_ms: steps["chunk_ms"].as_u64().unwrap_or(1),
            models_ms: steps["models_ms"].as_u64().unwrap_or(0),
            window,
            bytes_per_token,
            cache: true,
        };
        let (port, _) = rt.block_on(serve::serve(cfg, 0)).unwrap();
        Self { dir, home, work, port, _rt: rt }
    }

    pub fn env(&self) -> Vec<(String, String)> {
        vec![
            ("CONSTRUCT_HOME".into(), self.home.display().to_string()),
            ("CONSTRUCT_BASE_URL".into(), format!("http://127.0.0.1:{}/v1", self.port)),
            ("OPENAI_API_KEY".into(), "test".into()),
            ("CONSTRUCT_LEARN_DEBOUNCE_MS".into(), "0".into()),
            // Motion makes a frame depend on when it was taken; snapshots need it still.
            ("CONSTRUCT_MOTION".into(), "off".into()),
            // The splash rotates its logo per launch; snapshots need one.
            ("CONSTRUCT_SPLASH".into(), "classic".into()),
            // Empty means unset: the developer's shell must not change what the tests see.
            ("OPENROUTER_API_KEY".into(), String::new()),
            ("TYPESAFE_API_KEY".into(), String::new()),
            ("EXA_API_KEY".into(), String::new()),
            ("BRAVE_API_KEY".into(), String::new()),
            ("TAVILY_API_KEY".into(), String::new()),
            ("CONSTRUCT_MODEL".into(), String::new()),
            ("CONSTRUCT_JEV".into(), String::new()),
            ("CONSTRUCT_SANDBOX".into(), String::new()),
            ("CONSTRUCT_SANDBOX_PROBE".into(), String::new()),
            ("DECK_BOUNDARY_URL".into(), String::new()),
            ("DECK_MANAGED".into(), String::new()),
            ("DECK_CONTROL_URL".into(), String::new()),
            ("DECK_CONTROL_TOKEN".into(), String::new()),
            ("CONSTRUCT_TRACE".into(), String::new()),
            // Trust policy (#293): the developer's CA override must not reach a test.
            ("CONSTRUCT_CA_FILE".into(), String::new()),
        ]
    }

    pub fn config(&self, toml: &str) {
        std::fs::create_dir_all(&self.home).unwrap();
        std::fs::write(self.home.join("config.toml"), toml).unwrap();
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.run_with(&[], args)
    }

    pub fn run_with(&self, extra: &[(&str, &str)], args: &[&str]) -> Output {
        self.run_in(&self.work, extra, args)
    }

    /// Apply this test home's environment to `c`: empty values are removed so
    /// the developer's keys or settings never reach the child.
    pub fn apply(&self, c: &mut Command) {
        for (k, v) in self.env() {
            if v.is_empty() {
                c.env_remove(k);
            } else {
                c.env(k, v);
            }
        }
    }

    pub fn run_in(&self, dir: &Path, extra: &[(&str, &str)], args: &[&str]) -> Output {
        let mut c = Command::new(construct());
        c.args(args).current_dir(dir);
        self.apply(&mut c);
        c.envs(extra.iter().copied());
        c.output().unwrap()
    }

    /// What each request's `Authorization` header looked like, in arrival order:
    /// null, or the scheme and the token's first four characters.
    /// The endpoint appends this file while it runs, so a line can be caught
    /// half-written; read until every line parses.
    pub fn auth_seen(&self) -> Vec<Value> {
        let path = self.dir.join("log.jsonl");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            let log = std::fs::read_to_string(&path).unwrap_or_default();
            match log.lines().map(serde_json::from_str::<Value>).collect::<Result<Vec<_>, _>>() {
                Ok(rows) => return rows.into_iter().map(|v| v["auth"].clone()).collect(),
                Err(e) if std::time::Instant::now() >= deadline => panic!("reading {}: {e}", path.display()),
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(10)),
            }
        }
    }

    /// Every request body the harness sent, in order.
    pub fn requests(&self) -> Vec<Value> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(self.dir.join("dump"))
            .map(|r| r.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        files.sort();
        files.iter().map(|p| serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap()).collect()
    }

    /// The journal file for sessions run in `dir`.
    pub fn journal_path(&self, dir: &Path) -> PathBuf {
        construct_core::journal::path(&construct_core::config::Paths { home: self.home.clone() }, dir)
    }

    /// Every row of the work dir's journal, in seq order, read with plain SQL.
    pub fn journal(&self) -> Vec<Row> {
        self.journal_in(&self.work)
    }

    /// Like `journal`, for sessions run in `dir`. A journal construct is still
    /// creating (file there, schema not yet, or locked by the writer) reads as
    /// no rows, so a caller polling it keeps polling.
    pub fn journal_in(&self, dir: &Path) -> Vec<Row> {
        let path = self.journal_path(dir);
        if !path.exists() {
            return vec![];
        }
        match read_rows(&path) {
            Ok(rows) => rows,
            Err(e) if journal_not_ready(&e) => vec![],
            Err(e) => panic!("reading {}: {e}", path.display()),
        }
    }

    /// Like `journal`, for a construct whose home is `home` (a peer with its
    /// own home, say) working in this env's work dir.
    pub fn journal_of(&self, home: &Path) -> Vec<Row> {
        let path =
            construct_core::journal::path(&construct_core::config::Paths { home: home.to_path_buf() }, &self.work);
        match path.exists().then(|| read_rows(&path)) {
            None => vec![],
            Some(Ok(rows)) => rows,
            Some(Err(e)) if journal_not_ready(&e) => vec![],
            Some(Err(e)) => panic!("reading {}: {e}", path.display()),
        }
    }

    /// Session ids in the work dir's journal, in the order they started.
    pub fn sessions(&self) -> Vec<String> {
        self.journal().into_iter().filter(|r| r.ty == "head").map(|r| r.session).collect()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        // Keep a failed test's directory for inspection; normal runs must not leak it.
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

fn read_rows(path: &Path) -> rusqlite::Result<Vec<Row>> {
    let db = rusqlite::Connection::open(path)?;
    let mut st = db.prepare("SELECT seq, session_id, type, v, at_ms, payload FROM events ORDER BY seq")?;
    st.query_map([], |r| {
        Ok(Row {
            seq: r.get(0)?,
            session: r.get(1)?,
            ty: r.get(2)?,
            v: r.get(3)?,
            at_ms: r.get(4)?,
            payload: serde_json::from_str(&r.get::<_, String>(5)?).unwrap(),
        })
    })?
    .collect()
}

/// The journal exists but its schema is not there yet, or the writer holds it.
fn journal_not_ready(e: &rusqlite::Error) -> bool {
    match e {
        rusqlite::Error::SqliteFailure(f, msg) => {
            matches!(f.code, rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                || msg.as_deref().is_some_and(|m| m.starts_with("no such table"))
        }
        _ => false,
    }
}

pub fn tool_names(req: &Value) -> Vec<String> {
    req["tools"]
        .as_array()
        .map(|t| t.iter().map(|x| x["function"]["name"].as_str().unwrap().to_string()).collect())
        .unwrap_or_default()
}

pub fn last_tool_result(req: &Value) -> String {
    req["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "tool")
        .map(|m| m["content"].as_str().unwrap_or("").to_string())
        .unwrap_or_default()
}

pub fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

/// Run a TUI drive script; on failure, panic with the driver's log (screens).
/// The one wrapper around `drive::run_script` for e2e tests.
pub fn play(d: &mut construct_dev::drive::Driver, script: &str) -> Value {
    play_to(d, &mut Vec::new(), script)
}

/// Like [`play`], but also appends the driver's log to `log` for later assertions.
pub fn play_to(d: &mut construct_dev::drive::Driver, log: &mut Vec<u8>, script: &str) -> Value {
    match construct_dev::drive::run_script(d, script, log) {
        Ok(v) => v,
        Err(e) => panic!("{e:#}\n{}", String::from_utf8_lossy(log)),
    }
}

/// Like [`play`], returning the driver's log text.
pub fn play_log(d: &mut construct_dev::drive::Driver, script: &str) -> String {
    let mut log = Vec::new();
    play_to(d, &mut log, script);
    String::from_utf8_lossy(&log).into_owned()
}

/// Like [`play`], returning the error instead of panicking.
pub fn play_result(d: &mut construct_dev::drive::Driver, script: &str) -> Result<(), String> {
    let mut log = Vec::new();
    construct_dev::drive::run_script(d, script, &mut log)
        .map(|_| ())
        .map_err(|e| format!("{e:#}\n{}", String::from_utf8_lossy(&log)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::AssertUnwindSafe;

    #[test]
    fn env_drop_removes_temp_dir() {
        let env = Env::new("drop-cleanup", serde_json::json!({ "steps": [] }));
        let dir = env.dir.clone();
        drop(env);
        assert!(!dir.exists(), "normal drop should remove {}", dir.display());
    }

    #[test]
    fn env_drop_preserves_temp_dir_during_panic() {
        let dir = Env::dir_for("drop-panic");
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let env = Env::new("drop-panic", serde_json::json!({ "steps": [] }));
            assert_eq!(env.dir, dir);
            panic!("keep the directory for inspection");
        }));
        assert!(result.is_err());
        assert!(dir.exists(), "panic should preserve {}", dir.display());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
