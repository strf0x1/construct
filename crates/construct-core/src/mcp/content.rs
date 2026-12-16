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
    use super::render;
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
}
