//! The `WakeTools` source's promise: the `wake` tool in the wakes group, which
//! a catalog without the source does not have, keeping the tool contract; and
//! a create the tool cannot run (no session to wake, a refused kind) starts
//! nothing.

use construct_core::config::ToolsConfig;
use construct_core::tools::contract::Scratch;
use construct_core::tools::{Catalog, Deck, Group, ToolSources};
use construct_core::wake::WakeSources;
use construct_tools_wake::WakeTools;

#[expect(clippy::unwrap_used, reason = "test helper: a catalog that fails to build fails the test")]
fn catalog() -> Catalog {
    let sources = ToolSources::default().with(WakeTools(WakeSources::builtin()));
    Catalog::build_extended(&ToolsConfig::default(), None, &Deck::default(), &sources).unwrap()
}

#[test]
fn the_wake_tool_joins_the_wakes_group() {
    let names: Vec<String> = catalog()
        .definitions(&[Group::Wakes])
        .iter()
        .map(|d| d["function"]["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names, ["wake"]);
    assert!(!Catalog::build(&ToolsConfig::default(), None).unwrap().groups().contains(&Group::Wakes), "core has none");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_tools_keep_the_tool_contract() {
    construct_core::tools::contract::holds(&catalog(), "wake-contract").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_create_with_no_session_or_a_refused_kind_sets_nothing() {
    let c = catalog();
    let h = Scratch::new("wake-refused");
    let err = |r: Result<construct_core::tools::Output, construct_core::tools::ToolError>| match r {
        Ok(o) => panic!("ran: {}", o.text),
        Err(e) => e,
    };
    let e = err(h.call(&c, "wake", r#"{"action":"create","kind":"timer","every":"1m"}"#).await);
    assert!(e.message.contains("needs a session"), "{}", e.message);
    let e = err(h.call(&c, "wake", r#"{"action":"create","kind":"webhook"}"#).await);
    assert!(e.message.contains("kind must be"), "{}", e.message);
    let listed = h.call(&c, "wake", r#"{"action":"list"}"#).await.unwrap();
    assert_eq!(listed.text, "no wakes set");
    let e = err(h.call(&c, "wake", r#"{"action":"remove"}"#).await);
    assert!(e.message.contains("remove needs the wake's id"), "{}", e.message);
}
