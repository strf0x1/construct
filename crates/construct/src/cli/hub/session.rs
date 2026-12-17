//! `construct hub prompt|cancel|session|sessions|answer` (#362, #418): drive
//! and inspect a peer's sessions through the running hub. The design choice:
//! leaving `--session` out always means the peer's interactive session, so
//! scripts written before wake lanes keep doing what they did.

use super::{ask, expect_ok};
use anyhow::{Result, bail};
use construct_hub::Files;
use construct_hub::control::Request;
use construct_hub::view::{self, SessionView};

/// A session request to the running hub; sessions need one.
async fn session(files: &Files, req: Request) -> Result<SessionView> {
    let resp = ask(files, &req).await?;
    expect_ok(resp.clone())?;
    match resp.and_then(|r| r.session) {
        Some(v) => Ok(*v),
        None => bail!("hub: no session in the reply"),
    }
}

pub(super) async fn prompt(files: &Files, id: String, text: String, wait: bool) -> Result<()> {
    let mut view = session(files, Request::Prompt { id: id.clone(), text, session: None }).await?;
    if !wait {
        println!("hub: sent to {id}; `construct hub session {id}` follows it");
        return Ok(());
    }
    while view.prompt.is_some() && view.error.is_none() {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        view = session(files, Request::Session { id: id.clone(), session: None, feed: None }).await?;
    }
    print!("{}", view.render());
    Ok(())
}

pub(super) async fn cancel(files: &Files, id: String, lane: Option<String>) -> Result<()> {
    session(files, Request::Cancel { id: id.clone(), session: lane, by: Some("user".into()) }).await?;
    println!("hub: cancel sent to {id}");
    Ok(())
}

pub(super) async fn restart(files: &Files, id: String) -> Result<()> {
    session(files, Request::New { id: id.clone() }).await?;
    println!("hub: {id} starts a fresh session");
    Ok(())
}

pub(super) async fn show(files: &Files, id: String, lane: Option<String>, json: bool) -> Result<()> {
    let view = session(files, Request::Session { id, session: lane, feed: None }).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&view)?);
    } else {
        print!("{}", view.render());
    }
    Ok(())
}

/// The interactive session first, then each wake lane.
pub(super) async fn list(files: &Files, id: String, json: bool) -> Result<()> {
    let view = session(files, Request::Session { id: id.clone(), session: None, feed: None }).await?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({ "session": view.session, "lanes": view.lanes }))?
        );
        return Ok(());
    }
    let state = view.turn.as_ref().and_then(|t| t["state"].as_str()).unwrap_or("idle");
    println!("interactive: {}  {state}", view.session.as_deref().unwrap_or("none yet"));
    if view.lanes.is_empty() {
        println!("wake lanes: none seen since the peer attached");
    } else {
        println!("wake lanes:");
        print!("{}", view::lanes(&id, &view.lanes, "  "));
    }
    Ok(())
}

pub(super) async fn answer(
    files: &Files,
    id: String,
    option: String,
    question: Option<usize>,
    lane: Option<String>,
) -> Result<()> {
    let req = Request::Answer { id: id.clone(), option: option.clone(), question, title: None, session: lane };
    session(files, req).await?;
    println!("hub: answered {id} with {option}");
    Ok(())
}
