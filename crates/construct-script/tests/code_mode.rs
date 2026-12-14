//! Code mode as a catalog sees it (#267, ADR 0080): `codemode` exists only
//! when `[tools.codemode] mode` is "on" or "only"; under "only" the model is
//! shown it in place of every tool a program may call, as TypeScript
//! signatures, and a direct call to one is refused; a program calls the session's tools
//! through the same `ctx.tools` a tool script gets (as `tools.<name>(...)` or
//! `tools.call(...)`), never itself or a script; a failed child throws a
//! `ToolCallError` it can catch; a tool that declares a return type gives
//! its value, `read` its text; `console.log` lines follow the answer; and
//! a broken or runaway program fails in prose that says what it printed.

use construct_core::config::{ScriptConfig, ToolsConfig};
use construct_core::tools::{Catalog, Deck, Group, ToolSources, contract::Scratch};
use construct_script::{Limits, ToolScripts};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

/// The call ceiling a code mode program runs under (`[script.codemode]`).
fn code_calls() -> usize {
    ScriptConfig::default().codemode.calls
}

fn scripts(tag: &str) -> ToolScripts {
    let root: PathBuf = std::env::temp_dir().join(format!("cs-code-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    ToolScripts::new(root.join("tools"), root.join("state.sqlite"), Limits::default(), &ScriptConfig::default())
}

fn config(mode: &str) -> ToolsConfig {
    let mut cfg = ToolsConfig::default();
    cfg.codemode.mode = mode.into();
    cfg
}

fn catalog(tag: &str, mode: &str) -> Arc<Catalog> {
    let sources = ToolSources::default().with(scripts(tag));
    let c = Catalog::build_extended(&config(mode), None, &Deck::default(), &sources).unwrap_or_else(|e| panic!("{e}"));
    Arc::new(c)
}

fn core_names(c: &Catalog) -> Vec<String> {
    c.definitions(&[Group::Core]).iter().map(|d| d["function"]["name"].as_str().unwrap_or("").to_string()).collect()
}

async fn program(s: &Scratch, c: &Arc<Catalog>, code: &str) -> Result<String, (String, String)> {
    let args = json!({ "code": code }).to_string();
    s.call_as_model(c, "call_1", "codemode", &args).await.map(|o| o.text).map_err(|e| (e.code.to_string(), e.message))
}

#[test]
fn codemode_is_a_core_tool_only_when_turned_on() {
    assert!(!core_names(&catalog("off", "off")).contains(&"codemode".to_string()));
    let on = catalog("on", "on");
    assert!(core_names(&on).contains(&"codemode".to_string()), "{:?}", core_names(&on));
    let sources = ToolSources::default().with(scripts("bad"));
    let err = Catalog::build_extended(&config("always"), None, &Deck::default(), &sources).err().map(|e| e.to_string());
    assert!(err.as_deref().is_some_and(|e| e.contains("[tools.codemode] mode")), "{err:?}");
}

fn model_names(c: &Catalog, groups: &[Group]) -> Vec<String> {
    let defs = c.model_definitions(groups);
    defs.iter().map(|d| d["function"]["name"].as_str().unwrap_or("").to_string()).collect()
}

#[test]
fn only_shows_codemode_in_place_of_the_tools_a_program_can_call() {
    let on = catalog("on-shown", "on");
    assert_eq!(model_names(&on, &[Group::Core]), core_names(&on), "on changes nothing the model is shown");

    let only = catalog("only-shown", "only");
    let groups = [Group::Core, Group::Scripts];
    assert_eq!(model_names(&only, &groups), ["codemode", "script"], "a script is not reachable, so stays");
    assert!(core_names(&only).contains(&"read".to_string()), "the catalog still has read");
    let defs = only.model_definitions(&groups);
    let desc = defs[0]["function"]["description"].as_str().unwrap_or_default();
    assert!(desc.contains("```ts\ninterface Tools {"), "{desc}");
    assert!(desc.contains("  read(args: {\n"), "{desc}");
    assert!(desc.contains("  bash(args: {\n"), "{desc}");
    assert!(!desc.contains("codemode(args"), "never itself: {desc}");
    assert!(!desc.contains("  script(args"), "never a script: {desc}");
    assert_eq!(only.fronted_by("read").as_deref(), Some("codemode"));
    assert_eq!(only.fronted_by("script"), None);
    assert_eq!(only.fronted_by("codemode"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_refuses_a_direct_call_that_a_program_still_makes() {
    let s = Scratch::new("codemode-only");
    std::fs::write(s.work().join("a.txt"), "alpha\n").unwrap_or_else(|e| panic!("{e}"));
    let c = catalog("only-call", "only");
    let direct = s.call_as_model(&c, "call_1", "read", &json!({ "path": "a.txt" }).to_string()).await;
    let err = direct.err().unwrap_or_else(|| panic!("a direct read ran"));
    assert_eq!(err.code, "fronted");
    assert!(err.message.contains("codemode") && err.message.contains("tools.read("), "{}", err.message);
    let out = program(&s, &c, r#"return await tools.read({ path: "a.txt" });"#).await;
    assert!(out.as_ref().is_ok_and(|o| o.contains("alpha")), "{out:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_reads_files_through_the_bridge_and_prints_after_its_answer() {
    let s = Scratch::new("codemode-read");
    std::fs::write(s.work().join("a.txt"), "alpha\n").unwrap_or_else(|e| panic!("{e}"));
    std::fs::write(s.work().join("b.txt"), "beta\n").unwrap_or_else(|e| panic!("{e}"));
    let c = catalog("read", "on");
    let out = program(
        &s,
        &c,
        r#"const a = await tools.read({ path: "a.txt" });
           const b = await tools.call("read", { path: "b.txt" });
           console.log("read", 2);
           const names = tools.list();
           return { a: a.includes("alpha"), b: b.includes("beta"),
                    self: names.includes("codemode"), script: names.includes("script"), read: names.includes("read") };"#,
    )
    .await
    .unwrap_or_else(|e| panic!("{e:?}"));
    let (answer, printed) = out.split_once("\n\nconsole:\n").unwrap_or_else(|| panic!("{out}"));
    let v: serde_json::Value = serde_json::from_str(answer).unwrap_or_else(|e| panic!("{e}: {answer}"));
    assert_eq!(v, json!({ "a": true, "b": true, "self": false, "script": false, "read": true }));
    assert_eq!(printed, "read 2");
}

/// Core's tools that declare `returns` give a program values: what `write`
/// and `edit` changed and `glob`'s paths; `read` still gives its text.
/// (`bash`'s `{ output, exit }` needs the sandbox helper, so the e2e test
/// `code_mode` proves it.)
#[tokio::test(flavor = "multi_thread")]
async fn core_tools_give_a_program_values_where_they_declare_them() {
    let s = Scratch::new("codemode-typed");
    let c = catalog("typed", "on");
    let out = program(
        &s,
        &c,
        r#"const w = await tools.write({ path: "n.txt", content: "one\ntwo\n" });
           const e = await tools.edit({ path: "n.txt", old_string: "two", new_string: "three" });
           const g = await tools.glob({ pattern: "*.txt" });
           const r = await tools.read({ path: "n.txt" });
           return { w, edited: [e.path, e.diff.includes("+three")], g, read: typeof r };"#,
    )
    .await
    .unwrap_or_else(|e| panic!("{e:?}"));
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    let want = json!({
        "w": { "path": "n.txt", "created": true, "lines": 2 },
        "edited": ["n.txt", true],
        "g": { "paths": ["n.txt"], "total": 1 },
        "read": "string",
    });
    assert_eq!(v, want);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_child_throws_a_tool_call_error_the_program_can_catch() {
    let s = Scratch::new("codemode-catch");
    let c = catalog("catch", "on");
    let out = program(
        &s,
        &c,
        r#"const settled = await Promise.allSettled([tools.read({ path: "missing.txt" })]);
           try { await tools.read({ path: "missing.txt" }); return "read it"; }
           catch (e) { return [settled[0].status, e.name, e.code, e.tool, e.message.startsWith("read: ")].join(" "); }"#,
    )
    .await
    .unwrap_or_else(|e| panic!("{e:?}"));
    assert!(out.starts_with("rejected ToolCallError ") && out.ends_with(" read true"), "{out}");
    assert!(!out.contains("ToolCallError undefined"), "the error carries its code: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_or_runaway_program_fails_and_says_what_it_printed() {
    let s = Scratch::new("codemode-fail");
    let c = catalog("fail", "on");
    let (code, msg) = program(&s, &c, "return (;").await.err().unwrap_or_default();
    assert_eq!(code, "program_failed", "{msg}");

    let (code, msg) =
        program(&s, &c, r#"console.log("before"); throw new Error("boom");"#).await.err().unwrap_or_default();
    assert_eq!(code, "program_failed");
    assert!(msg.contains("boom") && msg.contains("console:\nbefore"), "{msg}");
    assert!(msg.contains("tool calls the program made before failing did run"), "{msg}");

    let many =
        format!("for (let i = 0; i < {}; i++) await tools.glob({{ pattern: \"*.txt\" }}); return 1;", code_calls() + 1);
    let (_, msg) = program(&s, &c, &many).await.err().unwrap_or_default();
    assert!(msg.contains(&format!("at most {} calls", code_calls())), "{msg}");

    let ambient = program(&s, &c, "return typeof require + typeof fetch + typeof setTimeout;").await;
    assert_eq!(ambient, Ok("undefinedundefinedundefined".to_string()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_with_no_session_has_no_tools() {
    let s = Scratch::new("codemode-detached");
    let c = catalog("detached", "on");
    let out = s
        .call(&c, "codemode", &json!({ "code": "return tools.list().length;" }).to_string())
        .await
        .unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(out.text, "0");
}

#[tokio::test(flavor = "multi_thread")]
async fn configured_codemode_calls_ceiling_applies_at_runtime() {
    let root: PathBuf = std::env::temp_dir().join(format!("cs-code-cfg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut script = ScriptConfig::default();
    script.codemode.calls = 2;
    let ts = ToolScripts::new(root.join("tools"), root.join("state.sqlite"), Limits::default(), &script);
    let c = Arc::new(
        Catalog::build_extended(&config("on"), None, &Deck::default(), &ToolSources::default().with(ts))
            .unwrap_or_else(|e| panic!("{e:#}")),
    );
    let s = Scratch::new("codemode-cfg-calls");
    let ok = program(&s, &c, r#"await tools.glob({ pattern: "*" }); await tools.glob({ pattern: "*" }); return "ok";"#)
        .await;
    assert_eq!(ok, Ok("ok".to_string()));
    let (_, msg) = program(&s, &c, r#"for (let i = 0; i < 3; i++) await tools.glob({ pattern: "*" }); return 1;"#)
        .await
        .err()
        .unwrap_or_default();
    assert!(msg.contains("at most 2 calls"), "{msg}");
}
