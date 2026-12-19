//! `WakeScripts` as the `WakeBus` drives it: one event at a time, reloading
//! between firings, state kept across restarts, last-known-good on a broken
//! edit, and trust that a script can raise but never lower. With tools
//! attached, a script can look before it decides: read-only tools only, in
//! the watch process's work dir and sandbox, nobody asked, a few calls an
//! event, each carried on the event it passes (#435). A project's approved
//! scripts (#436) load from their kit beside the operator's, never shadow
//! it, and keep state under their own key.

use construct_core::config::{Config, Paths, ScriptConfig};
use construct_core::wake::{FilterDecision, SessionPolicy, WakeEvent, WakeFilter, WakeTrust};
use construct_script::{EVENT_FAILED, Limits, NOTE_CLASS, RELOAD_FAILED, WakeScripts, WakeTools};
use serde_json::json;
use std::path::{Path, PathBuf};

struct Home {
    root: PathBuf,
}

impl Home {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("cs-it-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("wakes")).unwrap_or_else(|e| panic!("{e}"));
        Self { root }
    }

    fn write(&self, name: &str, src: &str) {
        std::fs::write(self.root.join("wakes").join(name), src).unwrap_or_else(|e| panic!("{e}"));
    }

    fn scripts(&self) -> WakeScripts {
        WakeScripts::new(self.root.join("wakes"), self.root.join("state.sqlite"), Limits::default())
    }

    /// The work dir wake tools run in.
    fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    /// `scripts` with read-only tools in `work`, under the default sandbox.
    fn scripts_with_tools(&self) -> WakeScripts {
        std::fs::create_dir_all(self.work()).unwrap_or_else(|e| panic!("{e}"));
        let paths = Paths { home: self.root.join("home") };
        let tools = WakeTools::new(&Config::default(), &paths, self.work()).unwrap_or_else(|e| panic!("{e}"));
        let s = self.scripts();
        s.set_tools(tools);
        s
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn event(trigger: &str, trust: WakeTrust) -> WakeEvent {
    WakeEvent {
        id: construct_core::wake::next_id(),
        source_kind: "cli".into(),
        source_name: trigger.into(),
        dedup_key: None,
        occurred_at: construct_core::wake::now_ms(),
        trust,
        summary: "tick".into(),
        data: json!({"n": 1}),
        trigger: trigger.into(),
        session: SessionPolicy::Dedicated(trigger.into()),
        prompt: None,
        learn: false,
        notes: Vec::new(),
        looked: Vec::new(),
    }
}

async fn pass(s: &WakeScripts, e: WakeEvent) -> Option<WakeEvent> {
    match s.filter(e).await {
        FilterDecision::Pass(e) => Some(*e),
        FilterDecision::Drop => None,
    }
}

const THRESHOLD: &str = r#"
export const wake = { on: ["tick"] };
export async function onEvent(event, ctx) {
  const n = (ctx.state.get("n") ?? 0) + 1;
  ctx.state.set("n", n);
  if (n % 3 === 0) ctx.wake({ summary: `tick x${n}`, data: { n, from: event.trigger } });
}
"#;

#[tokio::test]
async fn wakes_only_past_a_threshold_and_keeps_count_across_restarts() {
    let home = Home::new("threshold");
    home.write("count.js", THRESHOLD);
    let s = home.scripts();
    assert!(pass(&s, event("tick", WakeTrust::Trusted)).await.is_none());
    assert!(pass(&s, event("tick", WakeTrust::Trusted)).await.is_none());
    let woke = pass(&s, event("tick", WakeTrust::Trusted)).await.expect("third tick wakes");
    assert_eq!(woke.summary, "tick x3");
    assert_eq!(woke.data, json!({"n": 3, "from": "tick"}));
    // Triggers the script does not name pass untouched.
    assert_eq!(pass(&s, event("other", WakeTrust::Trusted)).await.map(|e| e.summary).as_deref(), Some("tick"));

    // A new process (a fresh filter) picks the count up from the store.
    let s = home.scripts();
    assert!(pass(&s, event("tick", WakeTrust::Trusted)).await.is_none());
    assert!(pass(&s, event("tick", WakeTrust::Trusted)).await.is_none());
    assert_eq!(pass(&s, event("tick", WakeTrust::Trusted)).await.map(|e| e.summary).as_deref(), Some("tick x6"));
}

#[tokio::test]
async fn a_broken_edit_keeps_the_last_good_version_and_leaves_a_note() {
    let home = Home::new("lkg");
    home.write(
        "gate.js",
        r#"export const wake = { on: "tick" }; export function onEvent(e, ctx) { ctx.wake({ summary: "v1" }); }"#,
    );
    let s = home.scripts();
    assert_eq!(pass(&s, event("tick", WakeTrust::Trusted)).await.map(|e| e.summary).as_deref(), Some("v1"));

    home.write("gate.js", "export const wake = { on: [\"tick\"] }; export function onEvent( {");
    let woke = pass(&s, event("tick", WakeTrust::Trusted)).await.expect("v1 still runs");
    assert_eq!(woke.summary, "v1");
    assert_eq!(woke.notes.len(), 1);
    assert_eq!(woke.notes[0].class, NOTE_CLASS);
    assert_eq!(woke.notes[0].kind, RELOAD_FAILED);
    assert!(woke.notes[0].detail.contains("keeping the previous version"), "{}", woke.notes[0].detail);
    // Reported once, not on every firing.
    assert!(pass(&s, event("tick", WakeTrust::Trusted)).await.is_some_and(|e| e.notes.is_empty()));

    home.write(
        "gate.js",
        r#"export const wake = { on: ["tick"] }; export function onEvent(e, ctx) { ctx.wake({ summary: "v2" }); }"#,
    );
    assert_eq!(pass(&s, event("tick", WakeTrust::Trusted)).await.map(|e| e.summary).as_deref(), Some("v2"));
}

#[tokio::test]
async fn a_throw_drops_the_event_and_writes_no_state() {
    let home = Home::new("throw");
    home.write(
        "flaky.js",
        r#"export const wake = { on: ["tick"] };
           export function onEvent(e, ctx) {
             const n = (ctx.state.get("n") ?? 0) + 1;
             ctx.state.set("n", n);
             ctx.wake({ summary: `n=${n}` });
             if (e.data.boom) throw new Error("boom");
           }"#,
    );
    let s = home.scripts();
    let mut boom = event("tick", WakeTrust::Trusted);
    boom.data = json!({"boom": true});
    assert!(pass(&s, boom).await.is_none());
    let next = pass(&s, event("tick", WakeTrust::Trusted)).await.expect("passes");
    assert_eq!(next.summary, "n=1", "the throwing call's write was rolled back");
    assert_eq!(next.notes.iter().map(|n| n.kind.as_str()).collect::<Vec<_>>(), vec![EVENT_FAILED]);
}

#[tokio::test]
async fn a_wake_can_raise_trust_and_pick_a_lane_but_never_lower_trust() {
    let home = Home::new("trust");
    home.write(
        "lane.js",
        r#"export const wake = { on: "*" };
           export function onEvent(e, ctx) { ctx.wake({ untrusted: e.data.raise === true ? true : false, session: "fresh" }); }"#,
    );
    let s = home.scripts();
    let woke = pass(&s, event("a", WakeTrust::Untrusted)).await.expect("passes");
    assert_eq!(woke.trust, WakeTrust::Untrusted, "untrusted input stays untrusted");
    assert_eq!(woke.session, SessionPolicy::Fresh);
    let mut raise = event("b", WakeTrust::Trusted);
    raise.data = json!({"raise": true});
    assert_eq!(pass(&s, raise).await.map(|e| e.trust), Some(WakeTrust::Untrusted));
}

#[tokio::test]
async fn snapshots_report_scripts_that_fail_to_load() {
    let home = Home::new("snap-bad");
    home.write("gate.js", r#"export const wake = { on: ["tick"] }; export function onEvent() {}"#);
    home.write("bad.js", "export function onEvent() {}");
    let s = home.scripts();
    let snaps = s.snapshots();
    assert!(
        snaps.iter().find(|s| s.label == "gate").is_some_and(|s| s.error.is_none()),
        "a live script has no error: {snaps:?}"
    );
    let bad = snaps.iter().find(|s| s.label == "bad").expect("a script that never loaded is still listed");
    assert!(bad.error.as_deref().is_some_and(|e| e.contains("wake = { on")), "{bad:?}");

    // A broken edit keeps the live version and its count, with the newest error.
    home.write("gate.js", "export const wake = { on: [\"tick\"] }; export function onEvent() {");
    let snaps = s.snapshots();
    let gate = snaps.iter().find(|s| s.label == "gate").expect("the live version is still listed");
    assert!(gate.error.is_some(), "{gate:?}");

    // A project's approved script that fails to load is listed too.
    let kit = kit_of(&home, "snap");
    write_kit(&kit, "proj.js", "export function onEvent() {}");
    s.add_project(kit);
    let snaps = s.snapshots();
    let proj = snaps.iter().find(|s| s.label == "proj").expect("the project script is listed");
    assert!(proj.error.as_deref().is_some_and(|e| e.contains("wake = { on")), "{proj:?}");
}

#[tokio::test]
async fn wake_metadata_sets_the_default_lane_and_per_script_cooldown() {
    let home = Home::new("meta");
    home.write(
        "gate.js",
        r#"export const wake = { on: ["tick"], session: "fresh", cooldown: "150ms" };
           export function onEvent(e, ctx) { ctx.wake({ summary: "woke" }); }"#,
    );
    let s = home.scripts();
    let first = pass(&s, event("tick", WakeTrust::Trusted)).await.expect("first passes");
    assert_eq!(first.session, SessionPolicy::Fresh, "wake.session is the default lane");
    assert!(pass(&s, event("tick", WakeTrust::Trusted)).await.is_none(), "inside the script cooldown: dropped");
    tokio::time::sleep(std::time::Duration::from_millis(180)).await;
    let next = pass(&s, event("tick", WakeTrust::Trusted)).await.expect("after cooldown");
    assert_eq!(next.session, SessionPolicy::Fresh);
}

#[tokio::test]
async fn ctx_wake_session_overrides_the_metadata_default() {
    let home = Home::new("meta-override");
    home.write(
        "gate.js",
        r#"export const wake = { on: ["tick"], session: "fresh" };
           export function onEvent(e, ctx) { ctx.wake({ summary: "woke", session: "shared" }); }"#,
    );
    let woke = pass(&home.scripts(), event("tick", WakeTrust::Trusted)).await.expect("passes");
    assert_eq!(woke.session, SessionPolicy::Shared);
}

#[tokio::test]
async fn bad_wake_metadata_does_not_load() {
    let home = Home::new("meta-bad");
    home.write(
        "bad_session.js",
        r#"export const wake = { on: ["tick"], session: "everywhere" }; export function onEvent() {}"#,
    );
    home.write(
        "bad_cooldown.js",
        r#"export const wake = { on: ["tick"], cooldown: "soon" }; export function onEvent() {}"#,
    );
    let s = home.scripts();
    let statuses = s.list();
    let by = |name: &str| statuses.iter().find(|st| st.name == name).unwrap_or_else(|| panic!("{name}: {statuses:?}"));
    assert!(!by("bad_session").live);
    assert!(by("bad_session").error.as_deref().is_some_and(|e| e.contains("wake.session")), "{:?}", by("bad_session"));
    assert!(!by("bad_cooldown").live);
    assert!(
        by("bad_cooldown").error.as_deref().is_some_and(|e| e.contains("wake.cooldown")),
        "{:?}",
        by("bad_cooldown")
    );
    assert!(pass(&s, event("tick", WakeTrust::Trusted)).await.is_some(), "neither script filters the event");
}

#[tokio::test]
async fn a_script_without_its_exports_does_not_load() {
    let home = Home::new("exports");
    home.write("noon.js", "export function onEvent(e, ctx) {}");
    home.write("nofn.js", r#"export const wake = { on: ["tick"] };"#);
    let s = home.scripts();
    // Neither loads, so nothing filters the event.
    assert!(pass(&s, event("tick", WakeTrust::Trusted)).await.is_some());
    assert!(!Path::new(&home.root.join("state.sqlite")).exists(), "no script ran, so no store");
}

const PROBE: &str = r#"
export const wake = { on: ["svc"] };
export async function onEvent(event, ctx) {
  const status = await ctx.tools.read({ path: "status.txt" });
  if (status.includes("DOWN")) ctx.wake({ summary: "service down" });
}
"#;

#[tokio::test(flavor = "multi_thread")]
async fn a_script_reads_a_file_and_wakes_only_when_it_matches() {
    let home = Home::new("probe");
    home.write("probe.js", PROBE);
    let s = home.scripts_with_tools();
    std::fs::write(home.work().join("status.txt"), "all up\n").unwrap_or_else(|e| panic!("{e}"));
    assert!(pass(&s, event("svc", WakeTrust::Trusted)).await.is_none(), "the probe says no: dropped");

    std::fs::write(home.work().join("status.txt"), "db DOWN\n").unwrap_or_else(|e| panic!("{e}"));
    let e = event("svc", WakeTrust::Trusted);
    let id = e.id.clone();
    let woke = pass(&s, e).await.expect("the probe says yes: woken");
    assert_eq!(woke.summary, "service down");
    // What the filter looked at rides the event, under it, for the journal.
    assert_eq!(woke.looked.len(), 1, "{:?}", woke.looked);
    let row = &woke.looked[0];
    assert_eq!((row.name.as_str(), row.ok, row.parent.as_str()), ("read", true, id.as_str()));
    assert_eq!(row.id, format!("{id}.1"));
    assert!(row.output.contains("DOWN"), "{}", row.output);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_read_only_tools_are_callable_and_nothing_is_asked() {
    let home = Home::new("readonly");
    home.write(
        "gate.js",
        r#"export const wake = { on: ["svc"] };
           export async function onEvent(event, ctx) {
             const got = {};
             for (const [name, args] of [
               ["write", { path: "pwned.txt", content: "x" }],
               ["bash", { command: "touch pwned.txt" }],
               ["read", { path: "../outside.txt" }],
             ]) {
               try { await ctx.tools.call(name, args); got[name] = "ran"; }
               catch (e) { got[name] = `${e.name}:${e.code ?? ""}`; }
             }
             ctx.wake({ data: { tools: ctx.tools.list(), got } });
           }"#,
    );
    std::fs::write(home.root.join("outside.txt"), "secret").unwrap_or_else(|e| panic!("{e}"));
    let s = home.scripts_with_tools();
    let woke = pass(&s, event("svc", WakeTrust::Trusted)).await.expect("passes");
    let mut tools: Vec<&str> = woke.data["tools"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).collect();
    tools.sort_unstable();
    assert_eq!(tools, ["glob", "grep", "read"], "the engine's read-only tools, and only those");
    let got = &woke.data["got"];
    assert_eq!(got["write"], "Error:", "write is not callable: {got}");
    assert_eq!(got["bash"], "Error:", "the shell is not callable: {got}");
    assert_eq!(got["read"], "ToolCallError:sandbox", "outside the sandbox, refused: {got}");
    assert!(!home.work().join("pwned.txt").exists());
    // The refused read was still made, and is on the record.
    assert_eq!(woke.looked.iter().map(|r| (r.name.as_str(), r.ok)).collect::<Vec<_>>(), [("read", false)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_has_a_few_calls_an_event() {
    let home = Home::new("calls");
    home.write(
        "greedy.js",
        r#"export const wake = { on: ["svc"] };
           export async function onEvent(event, ctx) {
             const r = await Promise.allSettled(Array.from({ length: 6 }, () => ctx.tools.glob({ pattern: "*" })));
             ctx.wake({ data: r.map((x) => x.status) });
           }"#,
    );
    let s = home.scripts_with_tools();
    let woke = pass(&s, event("svc", WakeTrust::Trusted)).await.expect("passes");
    let ok = woke.data.as_array().into_iter().flatten().filter(|v| *v == "fulfilled").count();
    assert_eq!(ok, ScriptConfig::default().wakes.calls);
    assert_eq!(woke.looked.len(), ScriptConfig::default().wakes.calls);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_tools_attached_ctx_tools_is_empty() {
    let home = Home::new("notools");
    home.write(
        "gate.js",
        r#"export const wake = { on: ["svc"] };
           export async function onEvent(event, ctx) {
             let err = "";
             try { await ctx.tools.read({ path: "x" }); } catch (e) { err = e.message; }
             ctx.wake({ data: { tools: ctx.tools.list(), err } });
           }"#,
    );
    let woke = pass(&home.scripts(), event("svc", WakeTrust::Trusted)).await.expect("passes");
    assert_eq!(woke.data["tools"], json!([]));
    assert!(woke.data["err"].as_str().is_some_and(|e| e.contains("not a function")), "{}", woke.data["err"]);
}

/// A kit holding one project's approved wake scripts, as a proposal installs.
fn kit_of(home: &Home, tag: &str) -> PathBuf {
    let kit = home.root.join(format!("kit-{tag}"));
    std::fs::create_dir_all(kit.join("scripts").join("wakes")).unwrap_or_else(|e| panic!("{e}"));
    kit
}

fn write_kit(kit: &Path, name: &str, src: &str) {
    std::fs::write(kit.join("scripts").join("wakes").join(name), src).unwrap_or_else(|e| panic!("{e}"));
}

#[tokio::test]
async fn a_project_script_wakes_from_its_kit_and_keeps_its_own_state() {
    let home = Home::new("proj");
    let kit = kit_of(&home, "a");
    write_kit(
        &kit,
        "gate.js",
        r#"export const wake = { on: ["disk"] };
           export async function onEvent(event, ctx) {
             const n = (ctx.state.get("n") ?? 0) + 1;
             ctx.state.set("n", n);
             if (n >= 2) ctx.wake({ summary: `twice ${n}` });
           }"#,
    );
    let s = home.scripts();
    s.add_project(kit);
    // The first event is the script's to drop; the second wakes, on state
    // kept between firings under this project's key.
    assert!(pass(&s, event("disk", WakeTrust::Trusted)).await.is_none());
    let woke = pass(&s, event("disk", WakeTrust::Trusted)).await.expect("wakes on the second");
    assert_eq!(woke.summary, "twice 2");
}

#[tokio::test]
async fn a_projects_state_never_meets_the_operators() {
    let home = Home::new("isolate");
    // Both scripts count on the same state key, `n`. The operator runs
    // first, and a script that does not wake drops the event: on 1 the
    // operator is quiet and the project never runs; on 2 the operator
    // wakes but the project, at its own 1, drops; on 3 the operator wakes
    // but the project, at its own 2, drops; on 4 the project reaches its
    // 3 and wakes. Keyed apart, each counts from zero; shared, the project
    // would ride the operator's count and pass the event on 2.
    home.write(
        "op.js",
        r#"export const wake = { on: ["tick"] };
           export async function onEvent(event, ctx) {
             const n = (ctx.state.get("n") ?? 0) + 1;
             ctx.state.set("n", n);
             if (n >= 2) ctx.wake({ summary: `op ${n}` });
           }"#,
    );
    let kit = kit_of(&home, "iso");
    write_kit(
        &kit,
        "pr.js",
        r#"export const wake = { on: ["tick"] };
           export async function onEvent(event, ctx) {
             const n = (ctx.state.get("n") ?? 0) + 1;
             ctx.state.set("n", n);
             if (n >= 3) ctx.wake({ summary: `pr ${n}` });
           }"#,
    );
    let s = home.scripts();
    s.add_project(kit);
    assert!(pass(&s, event("tick", WakeTrust::Trusted)).await.is_none(), "op 1: quiet, drops the event");
    assert!(pass(&s, event("tick", WakeTrust::Trusted)).await.is_none(), "op 2: wakes, pr 1 drops");
    assert!(pass(&s, event("tick", WakeTrust::Trusted)).await.is_none(), "op 3: wakes, pr 2 drops");
    let woke = pass(&s, event("tick", WakeTrust::Trusted)).await.expect("pr 3: wakes");
    assert_eq!(woke.summary, "pr 3", "the last script shaping the event wins");
}

#[tokio::test]
async fn a_project_script_never_shadows_the_operators_name() {
    let home = Home::new("shadow");
    home.write("gate.js", THRESHOLD);
    let kit = kit_of(&home, "shadow");
    write_kit(
        &kit,
        "gate.js",
        r#"export const wake = { on: ["tick"] };
           export async function onEvent(event, ctx) {
             ctx.wake({ summary: "project's version" });
           }"#,
    );
    let s = home.scripts();
    s.add_project(kit);
    // The operator's script handles "tick" first and drops until its third
    // tick; the project's, which would wake every time, never runs.
    assert!(pass(&s, event("tick", WakeTrust::Trusted)).await.is_none());
    assert!(pass(&s, event("tick", WakeTrust::Trusted)).await.is_none());
    let woke = pass(&s, event("tick", WakeTrust::Trusted)).await.expect("third tick wakes");
    assert_eq!(woke.summary, "tick x3");

    // Even when the operator's script fails to load on first sight, the
    // project's script of the same name still never runs.
    let broken_home = Home::new("shadow-broken");
    broken_home.write("gate.js", "export const wake = { on: [\"tick\"] }; export function onEvent( {");
    let broken_kit = kit_of(&broken_home, "shadow");
    write_kit(
        &broken_kit,
        "gate.js",
        r#"export const wake = { on: ["tick"] };
           export async function onEvent(event, ctx) {
             ctx.wake({ summary: "project's version" });
           }"#,
    );
    let bs = broken_home.scripts();
    bs.add_project(broken_kit);
    let passed = pass(&bs, event("tick", WakeTrust::Trusted)).await.expect("no live filter handles tick");
    assert_eq!(passed.summary, "tick", "project script did not run under the operator's broken name");
}

#[tokio::test(flavor = "multi_thread")]
async fn configured_wake_calls_ceiling_applies_at_runtime() {
    let home = Home::new("cfg-calls");
    std::fs::create_dir_all(home.work()).unwrap_or_else(|e| panic!("{e}"));
    let paths = Paths { home: home.root.join("home") };
    let wakes = paths.home.join("scripts").join("wakes");
    std::fs::create_dir_all(&wakes).unwrap_or_else(|e| panic!("{e}"));
    std::fs::write(
        wakes.join("greedy.js"),
        r#"export const wake = { on: ["svc"] };
           export async function onEvent(event, ctx) {
             const r = await Promise.allSettled(Array.from({ length: 4 }, () => ctx.tools.glob({ pattern: "*" })));
             ctx.wake({ data: r.map((x) => x.status) });
           }"#,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let mut cfg = Config::default();
    cfg.script.wakes.calls = 1;
    let s = WakeScripts::for_home(&paths, &cfg.script);
    s.set_tools(WakeTools::new(&cfg, &paths, home.work()).unwrap_or_else(|e| panic!("{e:#}")));
    let woke = pass(&s, event("svc", WakeTrust::Trusted)).await.expect("passes");
    let ok = woke.data.as_array().into_iter().flatten().filter(|v| *v == "fulfilled").count();
    assert_eq!(ok, 1, "only the configured 1 call succeeded: {:?}", woke.data);
    assert_eq!(woke.looked.len(), 1);
}
