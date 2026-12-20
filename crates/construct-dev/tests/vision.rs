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
fn a_vision_model_gets_prompt_images_on_the_first_turn_without_the_blind_reminder() {
    // A prompt image (the clipboard / ACP path) reaches a vision model on the
    // first turn: the reminder must come from the selected model, not from the
    // tool context before its first request.
    let env = Env::new("vision-prompt", json!({ "steps": [ { "text": "a red square" } ] }));
    env.config("model = \"eye/vl\"\n[learn]\nenabled = false\n[models.\"eye/vl\"]\ntags = [\"vision\"]\n");
    let png = hex_png();
    let mut c = crate::acp::Client::start(&env);
    let _ = c.call("initialize", json!({ "protocolVersion": 1, "clientCapabilities": {} }));
    let (new, _) = c.call("session/new", json!({ "cwd": env.work.display().to_string(), "mcpServers": [] }));
    let sid = new["result"]["sessionId"].as_str().unwrap().to_string();
    let (done, _) = c.call(
        "session/prompt",
        json!({
            "sessionId": sid,
            "prompt": [
                { "type": "text", "text": "what is this?" },
                { "type": "image", "mimeType": "image/png", "data": construct_core::base64::encode(&png) }
            ]
        }),
    );
    assert_eq!(done["result"]["stopReason"], "end_turn", "{done}");
    c.finish();

    let req = env.requests().pop().unwrap();
    let user = req["messages"].as_array().unwrap().iter().rev().find(|m| m["role"] == "user").unwrap();
    let texts: Vec<&str> = user["content"].as_array().unwrap().iter().filter_map(|p| p["text"].as_str()).collect();
    let text = texts.join("\n");
    assert!(text.contains("what is this?"), "{text}");
    assert!(!text.contains("does not see images"), "vision model was told it cannot see: {text}");
    let urls = image_urls(&req);
    assert_eq!(urls.len(), 1, "{urls:?}");
    let data = construct_core::base64::decode(urls[0].strip_prefix("data:image/png;base64,").unwrap()).unwrap();
    assert_eq!(data.get(..8), Some(&b"\x89PNG\r\n\x1a\n"[..]), "the prompt's PNG reached the wire");
}

/// The 4×4 red PNG the clipboard test uses (75 bytes).
fn hex_png() -> Vec<u8> {
    const HEX: &str = "89504e470d0a1a0a0000000d4948445200000004000000040806000000a9f19e7e0000001249444154789c63f8cfc0f01f1933902e00003c401fe1e08177b40000000049454e44ae426082";
    HEX.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| pair.iter().fold(0u8, |acc, b| (acc << 4) | (*b as char).to_digit(16).unwrap() as u8))
        .collect()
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
