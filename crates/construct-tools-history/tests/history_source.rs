//! The `History` source's promise: both tools in the history group, in the
//! order they had inside core, and `journal_query` named for the sandbox's
//! denials only when the source is there.

use construct_core::config::{MemoryConfig, Paths, SandboxConfig, ToolsConfig};
use construct_core::event::Event;
use construct_core::event::payload::Request as Req;
use construct_core::llm::Message;
use construct_core::manifest::Manifest;
use construct_core::memory::Store;
use construct_core::permission::PolicyTools;
use construct_core::sandbox::Policy;
use construct_core::tools::{Catalog, Deck, Group, ToolSources};
use construct_core::tools::{Ctx, Tool};
use construct_tools_history::History;
use construct_tools_history::JournalQuery;
use serde_json::json;

#[test]
fn both_tools_join_the_history_group() {
    let sources = ToolSources::default().with(History);
    let c = Catalog::build_extended(&ToolsConfig::default(), None, &Deck::default(), &sources).unwrap();
    let names: Vec<String> =
        c.definitions(&[Group::History]).iter().map(|d| d["function"]["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(names, ["recall_result", "journal_query"]);
    assert!(
        !Catalog::build(&ToolsConfig::default(), None).unwrap().groups().contains(&Group::History),
        "core has none"
    );
}

#[test]
fn the_denials_name_journal_query_only_with_the_source() {
    let mut tools = PolicyTools::default();
    ToolSources::default().policy_tools(&mut tools);
    assert_eq!(tools.journal_query, None);
    ToolSources::default().with(History).policy_tools(&mut tools);
    assert_eq!(tools.journal_query, Some("journal_query"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_tools_keep_the_tool_contract() {
    let sources = ToolSources::default().with(History);
    let c = Catalog::build_extended(&ToolsConfig::default(), None, &Deck::default(), &sources).unwrap();
    construct_core::tools::contract::holds(&c, "history-contract").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn journal_query_usage_report_summarizes_latest_and_named_session() {
    let root = std::env::temp_dir().join(format!("construct-history-usage-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let paths = Paths { home: root.join("home") };
    let memory = Store::new(&paths, &MemoryConfig::default());
    let sandbox = Policy::new(&SandboxConfig::default(), &work, &paths);
    let (_tx, rx) = tokio::sync::watch::channel(false);
    let ctx = Ctx::new(work.clone(), paths.clone(), memory, rx, sandbox);
    let file = construct_core::journal::path(&paths, &work);
    let db = construct_core::journal::Journal::open(&file).unwrap();
    let head = |id: &str| Event::Head {
        id: id.into(),
        harness: "construct".into(),
        version: "0".into(),
        cwd: work.to_string_lossy().into_owned(),
        model: "m1".into(),
        manifest: Manifest::foreign(&construct_core::config::Config::default()),
        parent_session: None,
        parent_call_id: None,
        origin: None,
        fork_of: None,
        fork_seq: None,
    };
    db.append("s1", &head("s1")).unwrap();
    db.append("s1", &Event::System { message: Message::system("sys") }).unwrap();
    db.append("s1", &Event::User { message: Message::user("hi") }).unwrap();
    db.append(
        "s1",
        &Event::ToolStart { id: "1".into(), name: "read".into(), args: r#"{"path":"a.rs","offset":1}"#.into() },
    )
    .unwrap();
    db.append(
        "s1",
        &Event::ToolStart { id: "2".into(), name: "read".into(), args: r#"{"offset":1,"path":"a.rs"}"#.into() },
    )
    .unwrap();
    db.append(
        "s1",
        &Event::Usage {
            prompt: 100,
            completion: 10,
            cached: 80,
            cache_write: 0,
            cost: None,
            served: Some("m1".into()),
        },
    )
    .unwrap();
    db.append(
        "s1",
        &Event::Usage {
            prompt: 100,
            completion: 10,
            cached: 10,
            cache_write: 0,
            cost: None,
            served: Some("m1".into()),
        },
    )
    .unwrap();
    db.append(
        "s1",
        &Event::Request(Req { model: "m1".into(), bytes: 5000, n_tools: 3, tools: vec![], max_tokens: None }),
    )
    .unwrap();
    drop(db);
    let tool = JournalQuery;
    let out = tool.call(&ctx, json!({ "report": "usage" })).await.unwrap();
    for h in ["Spend by model", "Cache", "Repeated tool calls", "Context composition"] {
        assert!(out.text.contains(h), "{h}\n{}", out.text);
    }
    let data = out.data.as_ref().unwrap();
    assert_eq!(data["by_model"][0]["requests"], 2);
    assert_eq!(data["cache"]["drops"].as_array().unwrap().len(), 1);
    assert_eq!(data["repeated_calls"][0]["count"], 2);
    assert_eq!(data["context"]["last_request_bytes"], 5000);
    let named = tool.call(&ctx, json!({ "report": "usage", "session_id": "s1" })).await.unwrap();
    assert_eq!(named.data.as_ref().unwrap()["session_id"], "s1");
    let err = match tool.call(&ctx, json!({ "report": "bogus" })).await {
        Err(e) => e,
        Ok(_) => panic!("bogus report should fail"),
    };
    assert_eq!(err.code, "invalid");
    let _ = std::fs::remove_dir_all(&root);
}
