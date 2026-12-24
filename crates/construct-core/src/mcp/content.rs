//! A `tools/call` result as text for the model.
//!
//! The design choice a reader must know: nothing the server returned as text
//! is dropped. Text blocks and embedded resources' text pass through, links
//! and binary blocks become one line naming what they were, and
//! `structuredContent` stands in when there is no content to show.
//!
//! The images in a result come out beside the text ([`images`]): the adapter
//! attaches them to the model the same way `read` does (ADR 0085, issue
//! #490), and the placeholder line `render` leaves for them is what the
//! model connects the attachment to.

use crate::base64;
use serde_json::Value;
use std::path::Path;

/// One image a `tools/call` result carries, decoded.
pub struct RawImage {
    /// The mime the server claims; the adapter sniffs the bytes to be sure.
    pub mime: String,
    pub bytes: Vec<u8>,
    /// What to call it on the wire: a resource's file name, or none for a
    /// bare image block.
    pub name: Option<String>,
}

/// The images in a `tools/call` result: `image` blocks, and `resource`
/// blocks whose blob is an image. A block whose data is not base64 is
/// skipped — `render` still names it, so the model is never told of a
/// picture that cannot arrive.
pub fn images(res: &Value) -> Vec<RawImage> {
    let mut out = vec![];
    for b in res["content"].as_array().into_iter().flatten() {
        match b["type"].as_str() {
            Some("image") => {
                if let Some(bytes) = base64::decode(b["data"].as_str().unwrap_or_default()) {
                    out.push(RawImage { mime: b["mimeType"].as_str().unwrap_or_default().into(), bytes, name: None });
                }
            }
            Some("resource") => {
                let r = &b["resource"];
                if r["mimeType"].as_str().unwrap_or_default().starts_with("image/")
                    && let Some(bytes) = base64::decode(r["blob"].as_str().unwrap_or_default())
                {
                    let name = r["uri"]
                        .as_str()
                        .and_then(|u| Path::new(u).file_name().map(|n| n.to_string_lossy().into_owned()));
                    out.push(RawImage { mime: r["mimeType"].as_str().unwrap_or_default().into(), bytes, name });
                }
            }
            _ => {}
        }
    }
    out
}

/// Render a `resources/read` result: text contents as blocks, image blobs as
/// [`RawImage`]s with a placeholder line, other blobs as a size line.
pub fn resource_contents(res: &Value) -> (String, Vec<RawImage>) {
    let items: Vec<&Value> = res["contents"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
    let multiple = items.len() > 1;
    let mut blocks = Vec::new();
    let mut out_images = Vec::new();
    for item in &items {
        if let Some(text) = item["text"].as_str() {
            if multiple {
                blocks.push(format!("[resource {}]\n{text}", item["uri"].as_str().unwrap_or("?")));
            } else {
                blocks.push(text.to_string());
            }
        } else if let Some(blob) = item["blob"].as_str() {
            let mime = item["mimeType"].as_str().unwrap_or("application/octet-stream");
            let uri = item["uri"].as_str().unwrap_or("?");
            match base64::decode(blob) {
                Some(bytes) if mime.starts_with("image/") => {
                    let name = Path::new(uri).file_name().map(|n| n.to_string_lossy().into_owned());
                    out_images.push(RawImage { mime: mime.to_string(), bytes, name });
                    blocks.push(format!("[resource {uri} ({mime})]"));
                }
                Some(bytes) => blocks.push(format!("[resource {uri} ({mime}, {} bytes)]", bytes.len())),
                None => blocks.push(format!("[resource {uri} ({mime})]")),
            }
        }
    }
    (blocks.join("\n"), out_images)
}

/// Render a `prompts/get` result's messages as one string.
pub fn prompt_messages(res: &Value) -> String {
    let msgs: Vec<&Value> = res["messages"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
    let multiple = msgs.len() > 1;
    let mut parts = Vec::new();
    for m in &msgs {
        let role = m["role"].as_str().unwrap_or("user");
        let text = match &m["content"] {
            Value::String(s) => s.clone(),
            Value::Object(_) => block(&m["content"]),
            _ => String::new(),
        };
        if multiple && role != "user" {
            parts.push(format!("[{role}]\n{text}"));
        } else {
            parts.push(text);
        }
    }
    parts.join("\n\n")
}

pub fn render(res: &Value) -> String {
    let blocks: Vec<String> = res["content"].as_array().map(|c| c.iter().map(block).collect()).unwrap_or_default();
    if blocks.iter().all(|b| b.trim().is_empty())
        && let Some(s) = res.get("structuredContent")
    {
        return s.to_string();
    }
    if res.get("content").is_none() {
        return res.to_string();
    }
    blocks.join("\n")
}

fn block(b: &Value) -> String {
    let s = |k: &str| b[k].as_str().unwrap_or_default();
    match b["type"].as_str() {
        Some("text") => s("text").to_string(),
        Some("resource") => {
            let r = &b["resource"];
            match r["text"].as_str() {
                Some(t) => t.to_string(),
                None => format!("[resource {} ({})]", r["uri"].as_str().unwrap_or("?"), mime(r)),
            }
        }
        Some("resource_link") => {
            let name = if s("name").is_empty() { s("uri") } else { s("name") };
            let desc = if s("description").is_empty() { String::new() } else { format!(": {}", s("description")) };
            format!("[link {name} {}{desc}]", s("uri"))
        }
        Some(t @ ("image" | "audio")) => format!("[{t} ({})]", mime(b)),
        Some(t) => format!("[{t} content]"),
        None => b.to_string(),
    }
}

fn mime(v: &Value) -> &str {
    v["mimeType"].as_str().unwrap_or("unknown type")
}

#[cfg(test)]
mod tests {
    use super::{prompt_messages, render, resource_contents};
    use serde_json::json;

    #[test]
    fn keeps_resource_text_links_and_structured_content() {
        let r = json!({ "content": [
            { "type": "text", "text": "one" },
            { "type": "resource", "resource": { "uri": "file:///a.md", "text": "embedded" } },
            { "type": "resource", "resource": { "uri": "file:///b.png", "blob": "AA==", "mimeType": "image/png" } },
            { "type": "resource_link", "uri": "file:///c.rs", "name": "c.rs", "description": "the parser" },
            { "type": "image", "data": "AA==", "mimeType": "image/png" }
        ] });
        assert_eq!(
            render(&r),
            "one\nembedded\n[resource file:///b.png (image/png)]\n[link c.rs file:///c.rs: the parser]\n[image (image/png)]"
        );
        assert_eq!(render(&json!({ "content": [], "structuredContent": { "n": 3 } })), r#"{"n":3}"#);
    }

    #[test]
    fn resource_contents_handles_text_image_and_binary() {
        let (text, imgs) = resource_contents(&json!({ "contents": [
            { "uri": "file:///a.md", "mimeType": "text/markdown", "text": "hello" },
            { "uri": "file:///b.png", "mimeType": "image/png", "blob": "QUJD" },
            { "uri": "file:///c.bin", "mimeType": "application/octet-stream", "blob": "QUJD" }
        ] }));
        assert!(text.contains("[resource file:///a.md]") && text.contains("hello"), "{text}");
        assert!(text.contains("[resource file:///b.png (image/png)]"), "{text}");
        assert!(text.contains("[resource file:///c.bin (application/octet-stream, 3 bytes)]"), "{text}");
        assert_eq!(imgs.len(), 1);
        assert_eq!(imgs[0].bytes, b"ABC");
        assert_eq!(imgs[0].name.as_deref(), Some("b.png"));
    }

    #[test]
    fn prompt_messages_single_and_multi() {
        assert_eq!(
            prompt_messages(&json!({ "messages": [{ "role": "user", "content": { "type": "text", "text": "hi" } }] })),
            "hi"
        );
        let multi = prompt_messages(&json!({ "messages": [
            { "role": "assistant", "content": { "type": "text", "text": "first" } },
            { "role": "user", "content": "second" }
        ] }));
        assert_eq!(multi, "[assistant]\nfirst\n\nsecond");
    }
}
