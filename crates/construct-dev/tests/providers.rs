//! Named providers from the user's side (ADR 0027): two endpoints, each with
//! its own key and the same model id, switched with `/model`; a bare id two
//! providers list is refused; a loopback provider is sent no key.

use crate::common::*;
use construct_dev::drive;
use serde_json::{Value, json};

/// `a` and `b` both serve `x`, each on its own scripted endpoint with its own key.
fn two(a: &Env, b: &Env) -> String {
    format!(
        "model = \"a/x\"\n[learn]\nenabled = false\n\
         [providers.a]\nbase_url = \"http://127.0.0.1:{}/v1\"\napi_key_secret = \"A_KEY\"\n\
         [providers.a.models.x]\ncontext_window = 64000\n\
         [providers.b]\nbase_url = \"http://127.0.0.1:{}/v1\"\napi_key_secret = \"B_KEY\"\n\
         [providers.b.models.x]\ncontext_window = 32000\n",
        a.port, b.port
    )
}

/// A port on loopback whose server reads each request and closes the
/// connection unanswered, so a provider there fails at once with "connection
/// closed". A closed port (`127.0.0.1:1`) is not reliable for that: macOS
/// limits how many resets it sends for closed ports, and on a busy runner a
/// dropped one leaves the connect hanging. Reading the request first keeps
/// the close a clean one, never a reset.
fn dead_port() -> u16 {
    use std::io::{BufRead, BufReader};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let mut r = BufReader::new(s);
            let mut line = String::new();
            while r.read_line(&mut line).is_ok_and(|n| n > 0) && line != "\r\n" {
                line.clear();
            }
        }
    });
    port
}

const KEYS: [(&str, &str); 2] = [("A_KEY", "aaaa-1"), ("B_KEY", "bbbb-2")];

fn run(d: &mut drive::Driver, log: &mut Vec<u8>, script: &str) {
    if let Err(e) = drive::run_script(d, script, log) {
        panic!("{e:#}\n{}", String::from_utf8_lossy(log));
    }
}

#[test]
fn switching_providers_sends_each_request_to_its_own_endpoint_with_its_own_key() {
    let a = Env::new("providers-a", json!({ "steps": [{ "text": "from-a" }] }));
    let b = Env::new("providers-b", json!({ "steps": [{ "text": "from-b" }] }));
    a.config(&two(&a, &b));
    let mut env = a.env();
    env.extend(KEYS.map(|(k, v)| (k.to_string(), v.to_string())));
    let mut d =
        drive::Driver::spawn(&[construct().display().to_string()], &env, Some(a.work.to_str().unwrap()), 120, 34)
            .unwrap();
    let mut log = Vec::new();
    let (short, long) = (budget(3000), budget(5000));
    run(&mut d, &mut log, &format!("wait \"ask construct\" {short}\ntype hello\nkey enter\nwait \"from-a\" {long}\n"));
    run(&mut d, &mut log, &format!("type /model b/x\nkey enter\nwait \"model → b/x · 32k ctx\" {short}\n"));
    run(&mut d, &mut log, &format!("type again\nkey enter\nwait \"from-b\" {long}\n"));
    d.kill();

    // Each endpoint saw only its own request, its own key and the plain id.
    assert_eq!(a.auth_seen(), vec![json!("Bearer aaaa…")]);
    assert_eq!(b.auth_seen(), vec![json!("Bearer bbbb…")]);
    assert_eq!(a.requests()[0]["model"], "x");
    assert_eq!(b.requests()[0]["model"], "x");

    let rows = a.journal();
    let head = rows.iter().find(|r| r.ty == "head").unwrap();
    assert_eq!(head.payload["model"], "a/x");
    assert_eq!(head.payload["manifest"]["provider"], "a");
    assert_eq!(head.payload["manifest"]["context_window"], 64_000, "the provider's entry sets the window");
    assert_eq!(head.payload["manifest"]["window_source"], "catalog");
    let sw: Vec<&Row> = rows.iter().filter(|r| r.ty == "model").collect();
    assert_eq!(sw.len(), 1);
    assert_eq!((&sw[0].payload["model"], &sw[0].payload["provider"]), (&json!("b/x"), &json!("b")));
}

#[test]
fn a_bare_id_two_providers_list_is_refused_before_any_request() {
    let a = Env::new("providers-ambiguous-a", json!({ "steps": [{ "text": "no" }] }));
    let b = Env::new("providers-ambiguous-b", json!({ "steps": [{ "text": "no" }] }));
    a.config(&two(&a, &b));
    let out = a.run_with(&KEYS, &["--model", "x", "run", "--no-learn", "go"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(err.contains("\"x\" is served by more than one provider; pick one: a/x, b/x"), "{err}");
    assert!(a.auth_seen().is_empty() && b.auth_seen().is_empty(), "a request was sent");

    // In config.toml the same mistake names the setting.
    a.config(&two(&a, &b).replace("model = \"a/x\"", "model = \"x\""));
    let out = a.run_with(&KEYS, &["run", "--no-learn", "go"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("model: \"x\" is served by more than one provider"));
}

#[test]
fn a_loopback_provider_gets_no_key_and_a_missing_key_names_the_provider() {
    let a = Env::new("providers-keyless", json!({ "steps": [{ "text": "local-ok" }] }));
    let url = format!("http://127.0.0.1:{}/v1", a.port);
    a.config(&format!("model = \"local/m\"\n[providers.local]\nbase_url = \"{url}\"\n"));
    let out = a.run_with(&[("OPENROUTER_API_KEY", "orou-LEAK")], &["run", "--no-learn", "go"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(a.auth_seen(), vec![Value::Null], "a loopback provider takes no key, and never the fallback");
    assert_eq!(a.requests()[0]["model"], "m");

    let b = Env::new("providers-missing-key", json!({ "steps": [{ "text": "no" }] }));
    b.config(&format!("model = \"gpubox/m\"\n[providers.gpubox]\nbase_url = \"http://127.0.0.1:{}/v1\"\napi_key_secret = \"GPUBOX_API_KEY\"\n", b.port));
    let out = b.run_with(&[("GPUBOX_API_KEY", ""), ("OPENROUTER_API_KEY", "orou-LEAK")], &["run", "--no-learn", "go"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(err.contains("gpubox: no API key: set GPUBOX_API_KEY"), "{err}");
    assert!(b.auth_seen().is_empty());
}

fn stdout(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn providers_lists_each_one_and_test_probes_only_the_one_named() {
    let a = Env::new("providers-cli-a", json!({ "side": ["ok"], "steps": [{ "call": "ping", "args": {} }] }));
    let b = Env::new("providers-cli-b", json!({ "steps": [{ "text": "no" }] }));
    a.config(&two(&a, &b));
    let list = stdout(&a.run_with(&KEYS, &["providers"]));
    let row = |name: &str, port: u16, key: &str| {
        list.lines().any(|l| {
            l.split_whitespace().collect::<Vec<_>>().starts_with(&[
                name,
                &format!("http://127.0.0.1:{port}/v1"),
                "openai",
                key,
            ])
        })
    };
    assert!(row("a", a.port, "A_KEY") && row("b", b.port, "B_KEY"), "{list}");
    assert!(list.lines().any(|l| l.starts_with("default ")), "{list}");
    assert!(a.auth_seen().is_empty(), "list sends nothing");

    let out = a.run_with(&KEYS, &["providers", "test", "a", "--model", "mock"]);
    let text = stdout(&out);
    assert!(out.status.success(), "{text}{}", String::from_utf8_lossy(&out.stderr));
    for want in [
        "models  ok      2 listed",
        "reply   ok      \"ok\" from mock",
        "tools   ok      called ping",
        "window  131072 (stated by the server)",
    ] {
        assert!(text.contains(want), "missing {want:?}\n{text}");
    }
    assert_eq!(a.auth_seen(), vec![json!("Bearer aaaa…"); 2], "the reply and the tool call, with a's key");
    assert_eq!(a.requests()[1]["tools"][0]["function"]["name"], "ping");
    assert!(b.auth_seen().is_empty(), "b was not probed");
}

#[test]
fn providers_test_fails_on_a_model_that_wont_call_tools() {
    let a = Env::new("providers-cli-notools", json!({ "side": ["ok"], "steps": [{ "text": "I would rather not" }] }));
    let b = Env::new("providers-cli-notools-b", json!({ "steps": [] }));
    a.config(&two(&a, &b));
    let out = a.run_with(&KEYS, &["providers", "test", "a"]);
    assert!(!out.status.success());
    assert!(
        stdout(&out).contains("reply   ok      \"ok\" from x"),
        "the catalogued id is the default\n{}",
        stdout(&out)
    );
    assert!(stdout(&out).contains("tools   FAILED  no tool call"), "{}", stdout(&out));
    assert!(String::from_utf8_lossy(&out.stderr).contains("a: 1 of 3 checks failed"));
}

#[test]
fn an_error_from_a_named_provider_says_which_one_its_url_and_key() {
    let a = Env::new("providers-error", json!({ "steps": [{ "text": "never" }] }));
    // The fragment is not sent, so the request lands on /v1 and the mock answers 404.
    let url = format!("http://127.0.0.1:{}/v1#", a.port);
    a.config(&format!("model = \"c/m\"\n[providers.c]\nbase_url = \"{url}\"\n"));
    let out = a.run(&["run", "--no-learn", "go"]);
    let all = format!("{}{}", stdout(&out), String::from_utf8_lossy(&out.stderr));
    assert!(all.contains(&format!("c ({url}, no key): model endpoint returned 404")), "{all}");
}

#[test]
fn a_named_providers_model_list_sets_the_window_at_startup_and_is_cached() {
    let a = Env::new("providers-discover", json!({ "steps": [{ "text": "ok" }] }));
    // The scripted endpoint lists `mock/small` with a 32768-token window.
    a.config(&format!("model = \"a/mock/small\"\n[providers.a]\nbase_url = \"http://127.0.0.1:{}/v1\"\n", a.port));
    let out = a.run(&["run", "--no-learn", "--json", "go"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let head = a.journal().into_iter().find(|r| r.ty == "head").unwrap();
    assert_eq!(head.payload["manifest"]["context_window"], 32_768, "the window the server's list states");
    assert_eq!(head.payload["manifest"]["window_source"], "discovered");
    assert_eq!(a.requests()[0]["model"], "mock/small");
    let list = stdout(&a.run(&["providers"]));
    assert!(list.lines().any(|l| l.starts_with("a ") && l.contains("2 listed")), "the list is cached\n{list}");

    // `off` asks nothing: the default window stays.
    let b = Env::new("providers-discover-off", json!({ "steps": [{ "text": "ok" }] }));
    let cfg = format!(
        "model = \"a/mock/small\"\n[providers.a]\nbase_url = \"http://127.0.0.1:{}/v1\"\ndiscover = \"off\"\n",
        b.port
    );
    b.config(&cfg);
    assert!(b.run(&["run", "--no-learn", "go"]).status.success());
    let head = b.journal().into_iter().find(|r| r.ty == "head").unwrap();
    assert_eq!(head.payload["manifest"]["context_window"], 131_072);
    assert_eq!(head.payload["manifest"]["window_source"], "default");
}

#[test]
fn providers_add_probes_writes_one_table_in_place_and_refuses_what_would_break() {
    let a = Env::new("providers-add", json!({ "steps": [{ "text": "ok" }] }));
    let mine = "# mine\nmodel = \"openrouter/free\" # keep\n\n[learn]\nenabled = false\n";
    a.config(mine);
    let url = format!("http://127.0.0.1:{}/v1", a.port);
    let out = a.run(&["providers", "add", "box", "--url", &format!("{url}/")]);
    let text = stdout(&out);
    assert!(out.status.success(), "{text}{}", String::from_utf8_lossy(&out.stderr));
    assert!(text.contains("discover  openai (2 listed, windows up to 131072)"), "{text}");
    assert!(text.contains("key       none"), "a loopback server is keyless\n{text}");
    let written = std::fs::read_to_string(a.home.join("config.toml")).unwrap();
    assert_eq!(
        written,
        format!("{mine}\n[providers.box]\nbase_url = \"{url}\"\n"),
        "the rest of the file is untouched"
    );

    // The new provider runs at once, with the window its list states.
    let run = a.run(&["--model", "box/mock/small", "run", "--no-learn", "go"]);
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    assert_eq!(a.requests()[0]["model"], "mock/small");

    let again = a.run(&["providers", "add", "box", "--url", &url]);
    assert!(String::from_utf8_lossy(&again.stderr).contains("box is already a provider"));
    let dead_url = format!("http://127.0.0.1:{}/v1", dead_port());
    let dead = a.run(&["providers", "add", "dead", "--url", &dead_url]);
    assert!(String::from_utf8_lossy(&dead.stderr).contains("pass --discover off to add it unprobed"));
    let bad = a.run(&["providers", "add", "x", "--url", &url, "--discover", "carrier-pigeon"]);
    assert!(String::from_utf8_lossy(&bad.stderr).contains("one of openai, vllm, llama.cpp, ollama, off"));
    assert_eq!(std::fs::read_to_string(a.home.join("config.toml")).unwrap(), written, "refusals write nothing");

    // Unprobed, a hostname proves nothing about a key: it gets the name's.
    let off = a.run(&["providers", "add", "lan", "--url", "http://gpubox.invalid:8000/v1", "--discover", "off"]);
    let text = stdout(&off);
    assert!(text.contains("LAN_API_KEY, not set yet: construct secrets set LAN_API_KEY"), "{text}");
    assert!(
        std::fs::read_to_string(a.home.join("config.toml"))
            .unwrap()
            .ends_with("[providers.lan]\nbase_url = \"http://gpubox.invalid:8000/v1\"\ndiscover = \"off\"\n")
    );
    // A LAN address is local, like loopback: no key (ADR 0103).
    let lan = a.run(&["providers", "add", "lan2", "--url", "http://10.255.255.1:8000/v1", "--discover", "off"]);
    assert!(stdout(&lan).contains("key       none"), "{}", stdout(&lan));
}

/// Startup discovery is slower than a user: the list lands while `/model`
/// is already open, and the open box takes it without being reopened.
#[test]
fn a_list_that_lands_after_the_picker_opened_appears_in_it() {
    let a = Env::new("providers-late-list", json!({ "steps": [{ "text": "ok" }], "models_ms": 2000 }));
    a.config(&format!(
        "model = \"a/x\"\n[learn]\nenabled = false\n\
         [providers.a]\nbase_url = \"http://127.0.0.1:{}/v1\"\n[providers.a.models.x]\nlabel = \"X\"\n",
        a.port
    ));
    let mut d =
        drive::Driver::spawn(&[construct().display().to_string()], &a.env(), Some(a.work.to_str().unwrap()), 120, 34)
            .unwrap();
    let mut log = Vec::new();
    let (short, long) = (budget(3000), budget(8000));
    run(
        &mut d,
        &mut log,
        // The box is open before the list lands: no list yet, and no listed model.
        &format!("wait \"ask construct\" {short}\ntype /model\nkey enter\nwait \"1 catalogued · no list\" {short}\n"),
    );
    assert!(!d.text().contains("a/mock/small"));
    run(&mut d, &mut log, &format!("wait \"1 catalogued · 2 listed\" {long}\nwait \"a/mock/small\" {short}\n"));
    assert!(d.text().contains("▸ a/x"), "the running model is still highlighted\n{}", d.text());
    d.kill();
}

#[test]
fn a_provider_name_that_hides_listed_ids_is_warned_about() {
    let a = Env::new("providers-shadow", json!({ "steps": [{ "text": "ok" }] }));
    // The endpoint lists `mock/small`; a provider called `mock` takes `mock/…`.
    a.config(&format!(
        "model = \"mock/mock/small\"\n[providers.mock]\nbase_url = \"http://127.0.0.1:{}/v1\"\n",
        a.port
    ));
    let out = a.run(&["run", "--no-learn", "go"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    let want = "provider \"mock\" takes every mock/… selector, so 1 id(s) in mock's models (e.g. mock/small) are reached as mock/mock/small";
    assert!(err.contains(want), "{err}");
    assert_eq!(a.requests()[0]["model"], "mock/small", "the qualified form reaches it");
    assert!(stdout(&a.run(&["providers"])).contains(&format!("warning: {want}")));
}

fn picker_driver(env: &Env) -> drive::Driver {
    drive::Driver::spawn(&[construct().display().to_string()], &env.env(), Some(env.work.to_str().unwrap()), 120, 34)
        .unwrap()
}

/// A provider whose server failed the startup fetch is marked in the box,
/// with when and why, and `construct providers` says the same.
#[test]
fn an_unreachable_provider_is_marked_in_the_picker_with_the_cause() {
    let a = Env::new("providers-reach", json!({ "steps": [{ "text": "ok" }] }));
    a.config(&format!(
        "model = \"up/x\"\n[learn]\nenabled = false\n\
         [providers.up]\nbase_url = \"http://127.0.0.1:{}/v1\"\n[providers.up.models.x]\n\
         [providers.down]\nbase_url = \"http://127.0.0.1:{}/v1\"\n[providers.down.models.y]\n",
        a.port,
        dead_port()
    ));
    let mut d = picker_driver(&a);
    let mut log = Vec::new();
    let (short, slow) = (budget(3000), budget(10_000));
    run(
        &mut d,
        &mut log,
        &format!(
            "wait \"ask construct\" {short}\nsleep 1500\ntype /model\nkey enter\nwait \"search models…\" {short}\n"
        ),
    );
    // Startup discovery is the only thing that asks a server, and on a loaded
    // runner it can still be running when the box opens; the box fills in as
    // each provider answers.
    run(&mut d, &mut log, &format!("wait \"down · unreachable\" {slow}\nwait \"Reach       listed\" {short}\n"));
    run(
        &mut d,
        &mut log,
        &format!("type down/y\nwait \"Reach       unreachable\" {short}\nwait \"connection closed\" {short}\n"),
    );
    d.kill();
    let list = stdout(&a.run(&["providers"]));
    assert!(
        list.lines().any(|l| l.starts_with("down ") && l.contains("unreachable") && l.contains("connection closed")),
        "{list}"
    );
}

/// A list that lands after the session started (a provider other than the
/// running one, refreshed in the background) reaches an open box.
#[test]
fn a_background_list_that_lands_after_startup_reaches_the_open_picker() {
    let a = Env::new("providers-landed-a", json!({ "steps": [{ "text": "ok" }] }));
    let b = Env::new("providers-landed-b", json!({ "steps": [], "models_ms": 2500 }));
    a.config(&format!(
        "model = \"a/x\"\n[learn]\nenabled = false\n\
         [providers.a]\nbase_url = \"http://127.0.0.1:{}/v1\"\ndiscover = \"off\"\n[providers.a.models.x]\n\
         [providers.b]\nbase_url = \"http://127.0.0.1:{}/v1\"\n[providers.b.models.y]\n",
        a.port, b.port
    ));
    let mut d = picker_driver(&a);
    let mut log = Vec::new();
    let (short, long) = (budget(3000), budget(8000));
    run(
        &mut d,
        &mut log,
        &format!(
            "wait \"ask construct\" {short}\ntype /model\nkey enter\ntype b/\nwait \"1 catalogued · no list\" {short}\n"
        ),
    );
    assert!(!d.text().contains("b/mock/small"));
    run(&mut d, &mut log, &format!("wait \"b/mock/small\" {long}\nwait \"1 catalogued · 2 listed\" {short}\n"));
    d.kill();
}

#[test]
fn list_models_sends_bearer_auth_for_keyed_provider() {
    use axum::http::{HeaderMap, StatusCode};

    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let port = rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let app = axum::Router::new().route(
            "/v1/models",
            axum::routing::get(|headers: HeaderMap| async move {
                let auth = headers.get("authorization").and_then(|v| v.to_str().ok());
                if auth != Some("Bearer keyed-secret-123") {
                    return (StatusCode::UNAUTHORIZED, axum::Json(json!({"error": "missing bearer"})));
                }
                (
                    StatusCode::OK,
                    axum::Json(json!({
                        "data": [{ "id": "local-qwen", "max_model_len": 65536 }]
                    })),
                )
            }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        port
    });

    let env = Env::new("providers-keyed-models", json!({ "steps": [] }));
    env.config(&format!(
        "model = \"keyed/local-qwen\"\n[learn]\nenabled = false\n\
         [providers.keyed]\nbase_url = \"http://127.0.0.1:{port}/v1\"\napi_key_secret = \"KEYED_TOKEN\"\n\
         [providers.keyed.models.local-qwen]\n"
    ));
    let out = env.run_with(&[("KEYED_TOKEN", "keyed-secret-123")], &["models", "--refresh"]);
    assert!(out.status.success(), "{}", text(&out));
    let body = stdout(&out);
    assert!(body.contains("local-qwen"), "{body}");
}

/// The issue's machine (#563): a keyless provider on the LAN, and a selected
/// model (the default OpenRouter router) whose endpoint cannot serve. No
/// setup box, no "no API key" error — the new session lands on the provider's
/// model, and its request carries no key.
#[test]
fn a_keyless_provider_serves_when_the_selected_model_cannot() {
    let a = Env::new("providers-keyless-landing", json!({ "steps": [{ "text": "ok" }] }));
    a.config(&format!(
        "[learn]\nenabled = false\n\
         [providers.local]\nbase_url = \"http://127.0.0.1:{}/v1\"\napi_key_secret = \"\"\n\
         [providers.local.models.small]\nlabel = \"Local small\"\ncontext_window = 64000\n",
        a.port
    ));
    // The default endpoint is off this machine and keyless of nothing: no
    // CONSTRUCT_BASE_URL override and no key, so the selection cannot serve.
    let mut env = a.env();
    for (k, v) in &mut env {
        if k == "CONSTRUCT_BASE_URL" || k == "OPENAI_API_KEY" {
            *v = String::new();
        }
    }
    let mut d =
        drive::Driver::spawn(&[construct().display().to_string()], &env, Some(a.work.to_str().unwrap()), 120, 34)
            .unwrap();
    let mut log = Vec::new();
    let long = budget(8000);
    // The landing notice arrives with the session, before any prompt.
    run(&mut d, &mut log, &format!("wait \"model → local/small (Local small) · 64k ctx\" {long}\nsnap startup\n"));
    run(&mut d, &mut log, &format!("type hello\nkey enter\nwait \"ok\" {long}\n"));
    d.kill();

    let text = String::from_utf8_lossy(&log);
    assert!(text.contains("model → local/small"), "the landing notice is on screen:\n{text}");
    assert!(!text.contains("no API key"), "the selection's missing key must not error:\n{text}");
    assert!(!text.contains("add a provider"), "the setup box must stay shut:\n{text}");
    assert_eq!(a.auth_seen(), vec![Value::Null], "the landed request carries no key");
    assert_eq!(a.requests()[0]["model"], "small");
    let rows = a.journal();
    let head = rows.iter().find(|r| r.ty == "head").unwrap();
    assert_eq!(head.payload["model"], "local/small");
    assert_eq!(head.payload["manifest"]["provider"], "local");
    assert_eq!(head.payload["manifest"]["context_window"], 64_000);
    assert!(d.text().contains("local/small"), "the status line shows the landed model:\n{}", d.text());
}

/// The issue's second scenario (#563): a fresh machine opens the setup box,
/// and adding the local server ends in a working shell — the new session
/// lands on the added provider's first listed model, whose request carries no
/// key. The box closes on the add, so the prompt is reachable at once.
#[test]
fn adding_a_provider_from_the_box_lands_the_session_on_it() {
    let a = Env::new("providers-box-landing", json!({ "steps": [{ "text": "ok" }] }));
    a.config("# fresh\n[learn]\nenabled = false\n");
    let mut env = a.env();
    for (k, v) in &mut env {
        if k == "CONSTRUCT_BASE_URL" || k == "OPENAI_API_KEY" {
            *v = String::new();
        }
    }
    let mut d =
        drive::Driver::spawn(&[construct().display().to_string()], &env, Some(a.work.to_str().unwrap()), 120, 34)
            .unwrap();
    let mut log = Vec::new();
    let (short, long) = (budget(3000), budget(8000));
    // The box opens on its own: nothing can serve yet.
    run(&mut d, &mut log, &format!("wait \"add a provider\" {short}\nwait \"type a url\" {short}\nsnap box\n"));
    run(&mut d, &mut log, &format!("type http://127.0.0.1:{}/v1\nkey enter\n", a.port));
    // The add lands the session on the provider's first listed model; the
    // box is closed by the add, so the prompt is reachable without a key.
    run(
        &mut d,
        &mut log,
        &format!("wait \"model → local/mock · 131k ctx\" {long}\nwait \"added local\" {short}\nsnap landed\n"),
    );
    run(&mut d, &mut log, &format!("type hello\nkey enter\nwait \"ok\" {long}\n"));
    d.kill();

    let text = String::from_utf8_lossy(&log);
    assert!(text.contains("added local"), "the add is announced:\n{text}");
    assert!(text.contains("model → local/mock"), "the session landed on the provider:\n{text}");
    assert!(!text.contains("no API key"), "{text}");
    assert_eq!(a.auth_seen(), vec![Value::Null], "the landed request carries no key");
    assert_eq!(a.requests()[0]["model"], "mock");
    let head = a.journal().into_iter().find(|r| r.ty == "head").unwrap();
    assert_eq!(head.payload["model"], "local/mock");
}

/// The setup box's three rough edges (ADR 0103): a pasted url reaches the box
/// (not the composer hidden behind it), a bare `host:port` is enough (scheme
/// and `/v1` are found by probing), and once a provider serves, the next
/// launch opens no box.
#[test]
fn a_bare_address_pasted_into_the_box_is_added_and_the_box_stays_shut_after() {
    let a =
        Env::new("providers-box-paste", json!({ "steps": [{ "text": "first-reply" }, { "text": "second-reply" }] }));
    a.config("# fresh\n[learn]\nenabled = false\n");
    let mut env = a.env();
    for (k, v) in &mut env {
        if k == "CONSTRUCT_BASE_URL" || k == "OPENAI_API_KEY" {
            *v = String::new();
        }
    }
    let spawn = || {
        drive::Driver::spawn(&[construct().display().to_string()], &env, Some(a.work.to_str().unwrap()), 120, 34)
            .unwrap()
    };
    let (short, long) = (budget(3000), budget(8000));
    let mut d = spawn();
    let mut log = Vec::new();
    run(&mut d, &mut log, &format!("wait \"type a url\" {short}\npaste 127.0.0.1:{}\n", a.port));
    run(&mut d, &mut log, &format!("wait \"127.0.0.1:{}\" {short}\nsnap pasted\nkey enter\n", a.port));
    run(
        &mut d,
        &mut log,
        &format!("wait \"added local\" {long}\ntype hello\nkey enter\nwait \"first-reply\" {long}\n"),
    );
    d.kill();
    let text = String::from_utf8_lossy(&log);
    assert!(!text.contains("no API key"), "{text}");
    let written = std::fs::read_to_string(a.home.join("config.toml")).unwrap();
    assert!(
        written.contains(&format!("[providers.local]\nbase_url = \"http://127.0.0.1:{}/v1\"\n", a.port)),
        "scheme and /v1 found by probing:\n{written}"
    );
    assert_eq!(a.requests()[0]["messages"].as_array().unwrap().last().unwrap()["content"], "hello");

    // The second launch is set up: no box, and the prompt reaches the provider.
    let mut d = spawn();
    let mut log = Vec::new();
    run(
        &mut d,
        &mut log,
        &format!("wait \"ask construct\" {short}\ntype again\nkey enter\nwait \"second-reply\" {long}\n"),
    );
    d.kill();
    let text = String::from_utf8_lossy(&log);
    assert!(!text.contains("add a provider"), "the box stays shut once a provider serves:\n{text}");
    assert_eq!(a.auth_seen(), vec![Value::Null, Value::Null], "a local server gets no key");
}

/// Two models behind one url (ADR 0108): each request carries its own model's
/// settings over the provider's, and what an entry leaves out is shared.
#[test]
fn two_models_of_one_provider_send_their_own_settings() {
    let env = Env::new("providers-model-settings", json!({ "steps": [{ "text": "one" }, { "text": "two" }] }));
    env.config(&format!(
        r#"
        model = "local/plain"
        temperature = 0.25
        [providers.local]
        base_url = "http://127.0.0.1:{}/v1"
        top_p = 0.5
        [providers.local.extra_body]
        top_k = 40
        chat_template_kwargs = {{ preserve_thinking = true }}
        [providers.local.models."tuned"]
        temperature = 0.75
        template_thinking = true
        reasoning_effort = "none"
        [providers.local.models."tuned".extra_body]
        top_k = 20
        "#,
        env.port
    ));
    for args in [&["run", "--no-learn", "go"][..], &["--model", "local/tuned", "run", "--no-learn", "go"]] {
        let out = env.run(args);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    let sent: Vec<Value> = env
        .requests()
        .iter()
        .map(|r| json!([r["model"], r["temperature"], r["top_p"], r["top_k"], r["chat_template_kwargs"]]))
        .collect();
    assert_eq!(
        sent,
        [
            json!(["plain", 0.25, 0.5, 40, { "preserve_thinking": true }]),
            json!(["tuned", 0.75, 0.5, 20, { "preserve_thinking": true, "enable_thinking": false }]),
        ]
    );
}
