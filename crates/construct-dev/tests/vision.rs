//! Vision: a model whose catalog entry is tagged `vision` sees the image
//! `read` returns, as a user message after the tool result carrying a
//! `data:` URL of the file's bytes. The journal keeps only a reference to
//! the project's blob store, every size the harness records leaves the
//! base64 out, and a resumed session sends the same pixels. A model without
//! the tag gets words only.

use crate::common::*;
use serde_json::{Value, json};

/// A 40×20 PNG header, padded so the bytes dwarf the rest of a request.
fn png() -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    b.extend(40u32.to_be_bytes());
    b.extend(20u32.to_be_bytes());
    b.extend(b"\x08\x06\0\0\0");
    b.extend((0..120_000u32).map(|i| (i % 251) as u8));
    b
}

fn read_png(name: &str, catalog: &str) -> (Env, Vec<u8>) {
    let steps = json!({ "steps": [
        { "call": "read", "args": { "path": "shot.png" } },
        { "text": "looked" },
        { "text": "still see it" },
    ] });
    let env = Env::new(name, steps);
    env.config(&format!("model = \"eye/vl\"\n[learn]\nenabled = false\n{catalog}"));
    let bytes = png();
    std::fs::write(env.work.join("shot.png"), &bytes).unwrap();
    let out = env.run(&["run", "--no-learn", "what is in shot.png?"]);
    assert!(out.status.success(), "{}", text(&out));
    (env, bytes)
}

/// The image URLs of the user messages a request carries.
fn image_urls(req: &Value) -> Vec<String> {
    req["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .filter_map(|m| m["content"].as_array())
        .flatten()
        .filter_map(|p| p["image_url"]["url"].as_str().map(String::from))
        .collect()
}

#[test]
fn a_vision_model_sees_the_image_and_the_journal_keeps_a_reference() {
    let (env, bytes) = read_png("vision-on", "[models.\"eye/vl\"]\ntags = [\"vision\"]\n");
    let reqs = env.requests();
    let after = reqs.last().unwrap();
    let want = format!("data:image/png;base64,{}", construct_core::base64::encode(&bytes));
    assert_eq!(image_urls(after), vec![want.clone()], "the file's own bytes, once");
    let msgs = after["messages"].as_array().unwrap();
    let tool = msgs.iter().position(|m| m["role"] == "tool").unwrap();
    assert_eq!(msgs[tool + 1]["role"], "user", "the image follows its tool result");
    assert!(last_tool_result(after).contains("attached below for you to see"), "{}", last_tool_result(after));

    // The journal names the blob; nothing it records holds the bytes.
    let rows = env.journal();
    let result = rows.iter().find(|r| r.ty == "tool_result").expect("a tool_result row");
    let image = &result.payload["message"]["images"][0];
    let name = image["blob"].as_str().unwrap();
    assert_eq!((name.len(), image["mime"].as_str(), image["width"].as_u64()), (64, Some("image/png"), Some(40)));
    let blob = env.journal_path(&env.work).parent().unwrap().join("blobs").join(name);
    assert_eq!(std::fs::read(&blob).unwrap(), bytes, "the store holds the bytes");
    assert!(rows.iter().all(|r| !r.payload.to_string().contains("base64")), "no base64 in the journal");
    let sizes: Vec<u64> =
        rows.iter().filter(|r| r.ty == "request").filter_map(|r| r.payload["bytes"].as_u64()).collect();
    assert!(sizes.iter().all(|&b| b < 40_000), "request sizes leave the image out: {sizes:?}");
    let end = rows.iter().find(|r| r.ty == "tool_end").unwrap();
    assert_eq!(end.payload["data"]["image"]["attached"], true);

    // A resumed session sends the same pixels from the store.
    let id = env.sessions().pop().unwrap();
    let out = env.run(&["--resume", &id, "run", "--no-learn", "and now?"]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(image_urls(env.requests().last().unwrap()), vec![want]);
}

#[test]
fn a_model_without_vision_gets_words_only() {
    let (env, _) = read_png("vision-off", "");
    let after = env.requests().pop().unwrap();
    assert!(image_urls(&after).is_empty());
    assert!(!after.to_string().contains("construct-blob:"), "no placeholder reaches the wire");
    let result = last_tool_result(&after);
    assert!(result.contains("not sent to the model") && !result.contains("attached"), "{result}");
    let rows = env.journal();
    let result = rows.iter().find(|r| r.ty == "tool_result").unwrap();
    assert!(result.payload["message"].get("images").is_none(), "nothing stored for a model that cannot see");
}
