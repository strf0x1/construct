//! A minimal MCP client over stdio and Streamable HTTP (+ legacy HTTP+SSE
//! fallback), speaking protocol 2025-11-25 down to 2024-11-05: initialize,
//! tools/list, tools/call, ping, progress, cancellation, and turn-boundary
//! `notifications/tools/list_changed` refresh. The default fixed surface starts
//! configured servers before request one; custom initial-list sessions start
//! them lazily when the model switches their group on.
//!
//! The design choice a reader must know: a stdio server is a model-chosen
//! action like a shell command, so it runs under `construct __sandbox` with
//! the workspace policy plus what its entry adds, a scrubbed environment plus
//! the secrets it names, and the helper sweeping whatever it started. A remote
//! HTTP server connects over `crate::http` with optional headers and
//! `bearer_secret` resolved via `secretspec`. Each server has its own slot, and
//! a dead server restarts on its next call. The fixed surface starts configured
//! servers in configuration order before request one.
//!
//! Not supported: sampling and elicitation.

use serde::{Deserialize, Serialize};
use serde_json::Value;

mod conn;
pub(crate) mod content;
mod extras;
mod manager;
pub mod oauth;
pub use extras::parse_prompt_args;
pub use extras::{RemotePrompt, RemoteResource};
pub use manager::Manager;

/// The note class a failed hot reload journals under.
pub const NOTE_CLASS: &str = "mcp";
pub const RELOAD_FAILED: &str = "reload_failed";
/// The `Perms::operation` names that gate an added or edited server.
pub const ADD_OPERATION: &str = "mcp.add";
pub const RELOAD_OPERATION: &str = "mcp.reload";

/// What OpenAI-compatible APIs accept as a function name: `[A-Za-z0-9_-]`,
/// at most 64 characters.
const NAME_MAX: usize = 64;

/// The wire name of a server's tool: `mcp__<server>__<tool>`, with any
/// character an API would reject replaced by `_`, and shortened to 64 with a
/// hash of the original when it is longer. Declared here and nowhere else;
/// `server_of` is its inverse (server names are checked at config load, so
/// they never need either).
pub fn wire_name(server: &str, tool: &str) -> String {
    let safe: String = tool.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    let name = format!("mcp__{server}__{safe}");
    if name.len() <= NAME_MAX {
        return name;
    }
    // FNV-1a: stable across builds, and two long names sharing a prefix
    // still get distinct wire names.
    let h = tool.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    format!("{}_{:08x}", crate::text::head(&name, NAME_MAX - 9), h as u32)
}

/// The server a wire name belongs to, if it is an MCP tool's.
pub fn server_of(name: &str) -> Option<&str> {
    name.strip_prefix("mcp__")?.split_once("__").map(|(s, _)| s)
}

/// One tool a server listed, as `tools/list` described it.
pub struct RemoteTool {
    pub name: String,
    pub description: String,
    pub schema: Value,
    /// The server's `readOnlyHint`. A hint from the server, so it only ever
    /// decides scheduling (read-only calls may run in parallel).
    pub readonly: bool,
    /// The server's `outputSchema`: the shape of a call's
    /// `structuredContent`, which a program gets in place of the text.
    pub output: Option<Value>,
}

/// What one `tools/call` gave: its text, its `structuredContent`, and the
/// images it carried, decoded (issue #490).
pub struct Called {
    pub text: String,
    pub structured: Option<Value>,
    pub images: Vec<content::RawImage>,
}

/// What one configured MCP server is doing, as the ambient rail shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum McpStatus {
    /// Configured but not started yet: servers start lazily.
    Idle,
    Starting,
    Connected {
        tools: usize,
    },
    Failed {
        error: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpSnapshot {
    pub name: String,
    pub status: McpStatus,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_names_are_api_safe_and_distinct() {
        assert_eq!(wire_name("docs", "resolve-library-id"), "mcp__docs__resolve-library-id");
        assert_eq!(wire_name("fs", "files.read"), "mcp__fs__files_read");
        let a = wire_name("server", &format!("{}_one", "x".repeat(70)));
        let b = wire_name("server", &format!("{}_two", "x".repeat(70)));
        assert!(a.len() == NAME_MAX && b.len() == NAME_MAX && a != b, "{a} {b}");
        assert_eq!(server_of(&a), Some("server"));
    }
}
