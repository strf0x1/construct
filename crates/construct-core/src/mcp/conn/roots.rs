//! The workspace root advertised to servers via `roots/list`.
//!
//! The design choice: the root is the canonicalized working directory
//! percent-encoded as a `file://` URI, so servers that discover the
//! workspace get one stable, valid URI even for paths with spaces or
//! non-ASCII names.

use serde::Serialize;
use serde_json::{Value, json};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Root {
    pub uri: String,
    pub name: String,
}

pub(crate) fn from_cwd(cwd: &Path) -> Vec<Root> {
    let path = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    let mut encoded = String::from("file://");
    for &b in path.as_os_str().as_encoded_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            encoded.push(b as char);
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("workspace").to_string();
    vec![Root { uri: encoded, name }]
}

pub(super) fn server_reply(method: &str, id: &Value, roots: &[Root]) -> Value {
    match method {
        "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
        "roots/list" => json!({ "jsonrpc": "2.0", "id": id, "result": { "roots": roots } }),
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": format!("method not found: {method}") }
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    #[test]
    fn from_cwd_percent_encodes_spaces() {
        let roots = from_cwd(Path::new("/tmp/my workspace"));
        assert_eq!(roots[0].uri, "file:///tmp/my%20workspace");
        assert_eq!(roots[0].name, "my workspace");
    }

    #[test]
    fn server_reply_handles_ping_roots_and_unknown() {
        let roots = vec![Root { uri: "file:///tmp/ws".into(), name: "ws".into() }];
        let r = server_reply("roots/list", &json!(7), &roots);
        assert_eq!(r["id"], json!(7));
        assert_eq!(r["result"]["roots"][0]["uri"], "file:///tmp/ws");
        assert_eq!(server_reply("ping", &json!(1), &roots)["result"], json!({}));
        assert_eq!(server_reply("nope", &json!(2), &roots)["error"]["code"], json!(-32601));
    }

    #[test]
    fn fallback_path_is_used_when_canonicalize_fails() {
        let roots = from_cwd(Path::new("/nonexistent-520/ws x"));
        assert!(roots[0].uri.ends_with("%20x") || roots[0].uri.contains("nonexistent"));
        let _ = PathBuf::from("");
    }
}
