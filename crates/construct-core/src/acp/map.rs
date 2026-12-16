//! `Event` to the ACP updates a client understands.
//!
//! The design choice: standard `session/update`s carry only what ACP can say
//! (text, thoughts, tool calls and their results). The rest of construct's
//! vocabulary (messages, usage, requests, compaction) has no ACP shape, so
//! a client that asks for it (`clientCapabilities._meta["com.sprawlcommons/construct"].events`)
//! also gets every event whole as a `_com.sprawlcommons/construct/event`
//! notification, the extension mechanism ACP reserves for underscore methods.
//! A construct parent journals those and ignores the lossy updates; any other
//! client never sees them.
//!
//! A tool result's images ride as ACP image content blocks beside the text
//! (issue #490): the bytes come from the blob store, and a client that shows
//! them renders the picture with the call that returned it. The prompt side
//! reads image blocks back ([`prompt_images`]), so a client that pastes a
//! picture sends it the way the wire expects.

use crate::base64;
use crate::blobs::Blobs;
use crate::event::Event;
use crate::llm::ImageRef;
use crate::tools::ToolKind;
use serde_json::{Value, json};

/// The reverse-DNS namespace ACP documents for extension methods and `_meta`
/// keys (issue #171). The bare names below are accepted for one release.
pub const EVENT_METHOD: &str = "_com.sprawlcommons/construct/event";
/// Where construct's extensions live in `_meta` objects.
pub const META_KEY: &str = "com.sprawlcommons/construct";
/// The turn state notification a client with live attach reads.
pub const TURN_METHOD: &str = "_com.sprawlcommons/construct/turn";
/// Deck's boundary extension: its `_meta` namespace and the informational
/// notification Deck sends after a late decision (ADR 0004 §6).
pub const DECK_KEY: &str = "com.sprawlcommons/deck";
pub const BOUNDARY_METHOD: &str = "_com.sprawlcommons/deck/boundary";
/// Under [`DECK_KEY`] only (no bare form): the GitHub operation API version
/// the `developer` tool speaks when this process has Deck's GitHub gateway
/// (contract 1.2.0 §11.1).
pub const GITHUB_OPERATIONS: &str = "github_operations";
pub const GITHUB_OPERATIONS_VERSION: u64 = 1;
/// Idempotent prompts (contract 1.3.0 §12): the agent capability under the
/// current key, the key's field in `session/prompt` `_meta` (ACP v2's name),
/// its length bound, and `error.data.reason` for a reused key.
pub const IDEMPOTENT_PROMPTS: &str = "idempotentPrompts";
pub const IDEMPOTENCY_KEY: &str = "idempotencyKey";
pub const IDEMPOTENCY_KEY_MAX: usize = 255;
pub const IDEMPOTENCY_CONFLICT: &str = "idempotency_key_conflict";

/// The bare names released builds use. Construct advertises both capability
/// keys and accepts both notification names for one release, so an old Deck
/// and an old construct still work; it sends the names the client asked for
/// (issue #171). Remove these next release.
pub const LEGACY_EVENT_METHOD: &str = "_construct/event";
pub const LEGACY_META_KEY: &str = "construct";
pub const LEGACY_TURN_METHOD: &str = "_construct/turn";
pub const LEGACY_DECK_KEY: &str = "deck";
pub const LEGACY_BOUNDARY_METHOD: &str = "_deck/boundary";

/// The notification names this client parses, chosen from what it put in
/// `clientCapabilities._meta`: the reverse-DNS names when it named them,
/// otherwise the bare names released builds use (issue #171).
#[derive(Clone, Copy)]
pub struct Wire {
    pub lossless: bool,
    pub event: &'static str,
    pub turn: &'static str,
}

impl Wire {
    /// `meta` is `clientCapabilities._meta`.
    pub fn for_client(meta: &Value) -> Self {
        let new = |field: &str| meta[META_KEY][field] == json!(true);
        Self {
            lossless: new("events") || meta[LEGACY_META_KEY]["events"] == json!(true),
            event: if new("events") { EVENT_METHOD } else { LEGACY_EVENT_METHOD },
            turn: if new("turn") { TURN_METHOD } else { LEGACY_TURN_METHOD },
        }
    }

    /// Before `initialize`, nothing has been negotiated.
    pub const fn legacy() -> Self {
        Self { lossless: false, event: LEGACY_EVENT_METHOD, turn: LEGACY_TURN_METHOD }
    }
}

/// The `update` payload of a `session/update` for this event, if ACP has a
/// shape for it. `kind_of` names a tool's category (its `Tool::kind`), and
/// `blobs` reads the images a finished call returned so the client sees them
/// with the call (issue #490).
pub fn update(ev: &Event, kind_of: &dyn Fn(&str) -> ToolKind, blobs: &Blobs) -> Option<Value> {
    Some(match ev {
        Event::Text { text } => chunk("agent_message_chunk", text),
        Event::Reasoning { text } => chunk("agent_thought_chunk", text),
        Event::ToolStart { id, name, args } => json!({
            "sessionUpdate": "tool_call",
            "toolCallId": id,
            "title": title(name, args),
            "kind": kind_of(name),
            "status": "in_progress",
            "rawInput": serde_json::from_str::<Value>(args).unwrap_or_else(|_| Value::String(args.clone())),
        }),
        Event::ToolEnd { id, ok, output, images, .. } => {
            let mut content = vec![json!({ "type": "content", "content": { "type": "text", "text": output } })];
            content.extend(image_blocks(images, blobs));
            json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": id,
                "status": if *ok { "completed" } else { "failed" },
                "content": content,
            })
        }
        _ => return None,
    })
}

/// Build a `tool_call` update. Each argument is a distinct piece of the call
/// (identity, result, the pictures it returned, the kind lookup), so they are
/// passed whole rather than bundled into a type only this function reads.
#[expect(clippy::too_many_arguments, reason = "one builder; each argument is a distinct piece of the call")]
pub(super) fn call(
    id: &str,
    name: &str,
    args: &str,
    status: &str,
    output: &str,
    images: &[ImageRef],
    blobs: &Blobs,
    kind_of: &dyn Fn(&str) -> ToolKind,
) -> Value {
    let mut v = json!({
        "sessionUpdate": "tool_call",
        "toolCallId": id,
        "title": title(name, args),
        "kind": kind_of(name),
        "status": status,
    });
    if let Ok(input) = serde_json::from_str::<Value>(args) {
        v["rawInput"] = input;
    }
    if !output.is_empty() || !images.is_empty() {
        let mut content = vec![];
        if !output.is_empty() {
            content.push(json!({ "type": "content", "content": { "type": "text", "text": output } }));
        }
        content.extend(image_blocks(images, blobs));
        v["content"] = json!(content);
    }
    v
}

/// One ACP image content block per reference whose blob this store holds; a
/// missing blob is left out, as the wire does (`Blobs::read`), so a client
/// never sees a picture the bytes cannot back.
fn image_blocks(images: &[ImageRef], blobs: &Blobs) -> Vec<Value> {
    images
        .iter()
        .filter_map(|r| {
            let bytes = blobs.read(&r.blob)?;
            Some(json!({
                "type": "content",
                "content": { "type": "image", "data": base64::encode(&bytes), "mimeType": r.mime }
            }))
        })
        .collect()
}

pub(super) fn chunk(kind: &str, text: &str) -> Value {
    json!({ "sessionUpdate": kind, "content": { "type": "text", "text": text } })
}

/// The tool and its first string argument; for a tool with an `operation`,
/// the operation and its target (`deck create <project>`, `deck prompt <id>`;
/// a create that leaves its project to Deck is `deck create`).
fn title(name: &str, args: &str) -> String {
    let v = serde_json::from_str::<Value>(args).unwrap_or_default();
    let s = |k: &str| v.get(k).and_then(Value::as_str);
    let arg = match s("operation") {
        Some(op) => [Some(op), s("id").or(s("project"))].into_iter().flatten().collect::<Vec<_>>().join(" "),
        None => v.as_object().and_then(|o| o.values().find_map(|x| x.as_str().map(str::to_string))).unwrap_or_default(),
    };
    if arg.is_empty() {
        name.to_string()
    } else {
        format!("{name} {}", crate::text::truncate(&arg.replace('\n', " "), 80))
    }
}

/// The text of a prompt's content blocks. Text and embedded text resources
/// are the content; a link is named, since construct reads files itself.
pub fn prompt_text(blocks: &[Value]) -> String {
    let mut parts = vec![];
    for b in blocks {
        let s = |k: &str| b.get(k).and_then(Value::as_str);
        match s("type") {
            Some("text") => parts.extend(s("text").map(str::to_string)),
            Some("resource_link") => parts.push(match (s("name"), s("uri")) {
                (Some(n), Some(u)) => format!("[{n}]({u})"),
                (_, Some(u)) => u.to_string(),
                _ => continue,
            }),
            Some("resource") => {
                let r = &b["resource"];
                if let Some(t) = r.get("text").and_then(Value::as_str) {
                    let uri = r.get("uri").and_then(Value::as_str).unwrap_or("");
                    parts.push(format!("<context uri=\"{uri}\">\n{t}\n</context>"));
                }
            }
            _ => {}
        }
    }
    parts.join("\n\n")
}

/// The base64 length of the largest attachable image, so a prompt cannot make
/// the reader loop decode an arbitrary amount before the size rule sees it.
const MAX_DATA_LEN: usize = (crate::tools::image::ATTACH_MAX / 3 + 1) * 4;

/// One image a prompt's content blocks carry, decoded: the picture a client
/// sent when the user pasted one (issue #490), as `(mime, bytes)`. A block
/// whose data is not base64, or longer than any attachable image, is skipped;
/// `prompt_text` ignores images either way.
pub fn prompt_images(blocks: &[Value]) -> Vec<(String, Vec<u8>)> {
    let mut out = vec![];
    for b in blocks {
        match b.get("type").and_then(Value::as_str) {
            Some("image") => {
                let data = b.get("data").and_then(Value::as_str).unwrap_or_default();
                if data.len() <= MAX_DATA_LEN
                    && let Some(bytes) = base64::decode(data)
                {
                    out.push((b.get("mimeType").and_then(Value::as_str).unwrap_or_default().to_string(), bytes));
                }
            }
            Some("resource") => {
                let r = &b["resource"];
                let mime = r.get("mimeType").and_then(Value::as_str).unwrap_or_default();
                let blob = r.get("blob").and_then(Value::as_str).unwrap_or_default();
                if mime.starts_with("image/")
                    && blob.len() <= MAX_DATA_LEN
                    && let Some(bytes) = base64::decode(blob)
                {
                    out.push((mime.to_string(), bytes));
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::OutputKind;
    use std::path::PathBuf;

    /// A store in its own directory, removed when the test ends.
    struct Store(PathBuf, Blobs);

    impl Drop for Store {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn store(tag: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("construct-map-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Store(dir.clone(), Blobs::at(dir))
    }

    /// A store with no blobs, for the text-only cases: `read` finds nothing.
    fn empty() -> Blobs {
        Blobs::at(PathBuf::from("/nonexistent-construct-map-empty"))
    }

    #[test]
    fn text_and_tools_map_and_the_rest_does_not() {
        let t = update(&Event::Text { text: "hi".into() }, &|_| ToolKind::Other, &empty()).unwrap();
        assert_eq!(
            (t["sessionUpdate"].as_str(), t["content"]["text"].as_str()),
            (Some("agent_message_chunk"), Some("hi"))
        );
        let start = Event::ToolStart { id: "c1".into(), name: "read".into(), args: r#"{"path":"a.txt"}"#.into() };
        let s = update(&start, &|_| ToolKind::Read, &empty()).unwrap();
        // The category is ACP's, the name stays in the title.
        assert_eq!((s["title"].as_str(), s["kind"].as_str()), (Some("read a.txt"), Some("read")));
        assert_eq!(s["rawInput"]["path"], "a.txt");
        // An operation tool's title names the operation and its target.
        for (args, want) in [
            (r#"{"operation":"create","brief":"Fix\nit","project":"git:abc"}"#, "deck create git:abc"),
            (r#"{"operation":"create","brief":"Fix it"}"#, "deck create"),
            (r#"{"operation":"prompt","id":"w1","text":"go"}"#, "deck prompt w1"),
            (r#"{"operation":"tasks"}"#, "deck tasks"),
        ] {
            let start = Event::ToolStart { id: "c2".into(), name: "deck".into(), args: args.into() };
            assert_eq!(update(&start, &|_| ToolKind::Execute, &empty()).unwrap()["title"], want);
        }
        let e = update(
            &Event::ToolEnd {
                id: "c1".into(),
                name: "read".into(),
                ok: false,
                output: "nope".into(),
                ms: 1,
                kind: OutputKind::Plain,
                data: None,
                code: None,
                images: vec![],
            },
            &|_| ToolKind::Other,
            &empty(),
        )
        .unwrap();
        assert_eq!((e["status"].as_str(), e["toolCallId"].as_str()), (Some("failed"), Some("c1")));
        assert!(update(&Event::TurnStart, &|_| ToolKind::Other, &empty()).is_none());
    }

    #[test]
    fn a_finished_call_carries_its_images_as_content_blocks() {
        let store = store("images");
        let blob = store.1.put(b"pixels").unwrap();
        let images = vec![ImageRef { blob, mime: "image/png".into(), name: "a.png".into(), width: None, height: None }];
        let e = update(
            &Event::ToolEnd {
                id: "c1".into(),
                name: "read".into(),
                ok: true,
                output: "see it".into(),
                ms: 1,
                kind: OutputKind::Plain,
                data: None,
                code: None,
                images,
            },
            &|_| ToolKind::Read,
            &store.1,
        )
        .unwrap();
        let content = e["content"].as_array().unwrap();
        assert_eq!(content.len(), 2);
        assert_eq!(content[0]["content"]["type"], "text");
        assert_eq!(content[1]["content"]["type"], "image");
        assert_eq!(content[1]["content"]["mimeType"], "image/png");
        assert_eq!(base64::decode(content[1]["content"]["data"].as_str().unwrap()).unwrap(), b"pixels");
        // A reference whose blob the store lacks is left out, not sent empty.
        let missing = vec![ImageRef {
            blob: "0".repeat(64),
            mime: "image/png".into(),
            name: "gone.png".into(),
            width: None,
            height: None,
        }];
        let e = update(
            &Event::ToolEnd {
                id: "c2".into(),
                name: "read".into(),
                ok: true,
                output: "x".into(),
                ms: 1,
                kind: OutputKind::Plain,
                data: None,
                code: None,
                images: missing,
            },
            &|_| ToolKind::Read,
            &store.1,
        )
        .unwrap();
        assert_eq!(e["content"].as_array().unwrap().len(), 1, "only the text block");
    }

    #[test]
    fn prompt_blocks_become_one_text() {
        let blocks = vec![
            json!({"type": "text", "text": "fix it"}),
            json!({"type": "resource_link", "name": "main.rs", "uri": "file:///w/main.rs"}),
            json!({"type": "resource", "resource": {"uri": "file:///w/a", "text": "body"}}),
            json!({"type": "image", "data": "x", "mimeType": "image/png"}),
        ];
        let t = prompt_text(&blocks);
        assert!(t.starts_with("fix it\n\n[main.rs](file:///w/main.rs)\n\n<context uri=\"file:///w/a\">\nbody"), "{t}");
    }

    #[test]
    fn prompt_images_come_out_decoded_and_the_rest_does_not() {
        let blocks = vec![
            json!({"type": "text", "text": "look"}),
            json!({"type": "image", "data": base64::encode(b"pixels"), "mimeType": "image/png"}),
            json!({"type": "image", "data": "not base64 !", "mimeType": "image/png"}),
            json!({"type": "resource", "resource": {"uri": "file:///w/b.png", "blob": base64::encode(b"more"), "mimeType": "image/png"}}),
        ];
        let images = prompt_images(&blocks);
        assert_eq!(images.len(), 2, "{images:?}");
        assert_eq!(images[0], ("image/png".to_string(), b"pixels".to_vec()));
        assert_eq!(images[1], ("image/png".to_string(), b"more".to_vec()));
    }
}
