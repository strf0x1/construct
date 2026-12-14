//! A program's tool calls run at the same time (#267, ADR 0080): calls it
//! starts before awaiting them overlap when they are read-only, a call that
//! changes things runs alone, at most `PARALLEL_MAX` run at once, and the
//! program's answer comes back only after every call it made has ended,
//! awaited or not. A slow test tool records how many calls overlap.

use construct_core::config::{ScriptConfig, ToolsConfig};
use construct_core::jobs::Jobs;
use construct_core::tools::{
    Catalog, Ctx, Deck, Group, Output, Tool, ToolError, ToolSource, ToolSources, contract::Scratch, def,
};
use construct_script::{Limits, PARALLEL_MAX, ToolScripts};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What the slow tools saw: calls running now, the most at once, and each
/// start and end in order.
#[derive(Default)]
struct Seen {
    now: AtomicUsize,
    most: AtomicUsize,
    log: Mutex<Vec<String>>,
}

impl Seen {
    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// `nap` (read-only) or `stamp` (changes things): sleeps, then answers.
struct Slow {
    name: &'static str,
    readonly: bool,
    seen: Arc<Seen>,
}

#[async_trait::async_trait]
impl Tool for Slow {
    fn name(&self) -> &str {
        self.name
    }
    fn group(&self) -> Group {
        Group::Core
    }
    fn definition(&self) -> Value {
        let schema = json!({ "type": "object", "properties": { "ms": { "type": "integer" } } });
        def(self.name, "sleep for ms", schema)
    }
    fn readonly(&self) -> bool {
        self.readonly
    }
    async fn call(&self, _ctx: &Ctx, args: Value) -> Result<Output, ToolError> {
        let ms = args.get("ms").and_then(Value::as_u64).unwrap_or(200);
        let n = self.seen.now.fetch_add(1, Ordering::SeqCst) + 1;
        self.seen.most.fetch_max(n, Ordering::SeqCst);
        self.seen.log.lock().unwrap_or_else(|e| e.into_inner()).push(format!("start {}", self.name));
        tokio::time::sleep(Duration::from_millis(ms)).await;
        self.seen.log.lock().unwrap_or_else(|e| e.into_inner()).push(format!("end {}", self.name));
        self.seen.now.fetch_sub(1, Ordering::SeqCst);
        Ok(Output::plain(format!("{} {ms}", self.name)))
    }
}

struct SlowTools(Arc<Seen>);

impl ToolSource for SlowTools {
    fn tools(&self, _cfg: &ToolsConfig, _deck: &Deck, _jobs: &Jobs) -> anyhow::Result<Vec<Arc<dyn Tool>>> {
        let (nap, stamp) = (
            Slow { name: "nap", readonly: true, seen: self.0.clone() },
            Slow { name: "stamp", readonly: false, seen: self.0.clone() },
        );
        Ok(vec![Arc::new(nap), Arc::new(stamp)])
    }
}

fn catalog(tag: &str) -> (Arc<Catalog>, Arc<Seen>) {
    let root = std::env::temp_dir().join(format!("cs-par-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let scripts =
        ToolScripts::new(root.join("tools"), root.join("state.sqlite"), Limits::default(), &ScriptConfig::default());
    let seen = Arc::new(Seen::default());
    let sources = ToolSources::default().with(scripts).with(SlowTools(seen.clone()));
    let mut cfg = ToolsConfig::default();
    cfg.codemode.mode = "on".into();
    let c = Catalog::build_extended(&cfg, None, &Deck::default(), &sources).unwrap_or_else(|e| panic!("{e}"));
    (Arc::new(c), seen)
}

async fn program(s: &Scratch, c: &Arc<Catalog>, code: &str) -> (Result<String, String>, Duration) {
    let args = json!({ "code": code }).to_string();
    let t = Instant::now();
    let out = s.call_as_model(c, "call_1", "codemode", &args).await.map(|o| o.text).map_err(|e| e.message);
    (out, t.elapsed())
}

#[tokio::test(flavor = "multi_thread")]
async fn read_only_calls_started_together_overlap() {
    let s = Scratch::new("par-read");
    let (c, seen) = catalog("read");
    let code = "const r = await Promise.allSettled([1, 2, 3, 4].map(() => tools.nap({ ms: 300 }))); \
                return r.map((x) => x.value);";
    let (out, took) = program(&s, &c, code).await;
    assert_eq!(out.as_deref(), Ok(r#"["nap 300","nap 300","nap 300","nap 300"]"#));
    assert_eq!(seen.most.load(Ordering::SeqCst), 4, "all four at once");
    assert!(took < Duration::from_millis(1100), "four 300 ms naps took {took:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_changes_things_runs_alone_in_the_order_asked() {
    let s = Scratch::new("par-write");
    let (c, seen) = catalog("write");
    let code = "await Promise.all([tools.nap({ ms: 150 }), tools.stamp({ ms: 100 }), tools.nap({ ms: 150 }), \
                tools.stamp({ ms: 100 })]); return 'ok';";
    let (out, _) = program(&s, &c, code).await;
    assert_eq!(out.as_deref(), Ok("ok"));
    assert_eq!(
        seen.log(),
        ["start nap", "end nap", "start stamp", "end stamp", "start nap", "end nap", "start stamp", "end stamp"],
        "a write waits for the calls before it, and the calls after wait for it"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn at_most_parallel_max_run_at_once() {
    let s = Scratch::new("par-cap");
    let (c, seen) = catalog("cap");
    let n = PARALLEL_MAX + 4;
    let code =
        format!("await Promise.all(Array.from({{ length: {n} }}, () => tools.nap({{ ms: 150 }}))); return 'ok';");
    let (out, _) = program(&s, &c, &code).await;
    assert_eq!(out.as_deref(), Ok("ok"));
    assert_eq!(seen.most.load(Ordering::SeqCst), PARALLEL_MAX);
    assert_eq!(seen.log().iter().filter(|l| l.starts_with("end")).count(), n, "every call ran");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_answer_waits_for_calls_the_program_never_awaited() {
    let s = Scratch::new("par-gate");
    let (c, seen) = catalog("gate");
    let (out, took) = program(&s, &c, "tools.stamp({ ms: 300 }); return 'early';").await;
    assert_eq!(out.as_deref(), Ok("early"));
    assert_eq!(seen.log(), ["start stamp", "end stamp"], "the unawaited call finished first");
    assert!(took >= Duration::from_millis(300), "returned after {took:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn time_waiting_on_calls_is_not_the_programs() {
    let s = Scratch::new("par-clock");
    let (c, _) = catalog("clock");
    // Twelve seconds of naps, past code mode's ten-second limit, in waves.
    let code = "for (let i = 0; i < 6; i++) await Promise.all([tools.nap({ ms: 2000 }), tools.nap({ ms: 2000 })]); \
                return 'rested';";
    let (out, _) = program(&s, &c, code).await;
    assert_eq!(out.as_deref(), Ok("rested"));
}
