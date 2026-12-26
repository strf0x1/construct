//! The tool surface. Every tool is one `impl Tool` that owns its name,
//! schema, group, execution and display hints; the `Catalog` is the set a
//! session has, built from `[tools]` config, and is the only thing the agent,
//! the learning pass and the UI ask about tools. A tool that is not in the
//! catalog does not exist.
//!
//! Tools are grouped; the core group is always present and the model
//! switches the others on with `enable_tools` when it needs them (nothing
//! routes a turn, ADR 0081). Once on, a group stays on for the session: the
//! tool list then only ever grows, which keeps provider prefix caches warm.

pub mod boundary;
mod builtin;
/// Image recognition and preparation, reused by the agent and the ACP server:
/// one decision about an image's pixels, made where the tools live.
pub(crate) use builtin::image;
pub mod call;
mod catalog;
#[cfg(any(test, feature = "test-support"))]
pub mod contract;
mod ctx;
mod group;
pub mod live;
pub mod repair;
mod source;

pub use crate::mcp::{McpSnapshot, McpStatus};
pub use builtin::{canonical, edit, glob, grep, mcp, read, shell, write};
pub use call::Call;
pub use catalog::Catalog;
pub use ctx::{Ctx, OUTPUT_MAX};
pub use group::Group;
pub use source::{Deck, LearnedDecision, LearnedTool, ToolSource, ToolSources, policy_tools};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;

/// The switch the model uses to turn on a group; its description lists
/// every group it can switch on. The agent answers it itself; it is not a
/// catalog tool.
pub const ENABLE_TOOLS: &str = "enable_tools";

/// Core's shell wire name, declared once here so `ctx`, `source` and `fs`
/// never depend upward on the `shell` implementation (`Shell::NAME` aliases this).
pub(crate) const SHELL_NAME: &str = "bash";

/// One tool: everything about it lives in its `impl`, and its wire name is
/// declared there and nowhere else.
#[async_trait::async_trait]
pub trait Tool: Send + Sync {
    /// Wire name the model calls.
    fn name(&self) -> &str;
    fn group(&self) -> Group;
    /// What the tool does, in ACP's vocabulary (`other` unless one fits).
    fn kind(&self) -> ToolKind {
        ToolKind::Other
    }
    /// The OpenAI function definition.
    fn definition(&self) -> Value;
    /// Changes nothing, so it may run beside other read-only calls.
    fn readonly(&self) -> bool {
        false
    }
    /// How the UI should show a call.
    fn display(&self) -> Display {
        Display::default()
    }
    /// Whether this tool stands in front of `other` (code mode's `only`,
    /// ADR 0080): the model is shown this tool in `other`'s place and a
    /// direct call to `other` is refused; `other` is still in the catalog,
    /// reachable through this tool. Never true for itself.
    fn fronts(&self, _other: &dyn Tool) -> bool {
        false
    }
    /// The JSON schema of the value a program (code mode, a tool script)
    /// gets from this tool in place of its text (ADR 0080): `Output::value`,
    /// or `ToolError::value` for a failure a program still gets as a value.
    /// `None` (the default) and a program gets the text.
    fn returns(&self) -> Option<Value> {
        None
    }
    /// The definition the model gets when this tool fronts others:
    /// `fronted` are their `program_definition`s, for the groups switched on.
    fn front_definition(&self, _fronted: &[Value]) -> Value {
        self.definition()
    }
    async fn call(&self, ctx: &Ctx, args: Value) -> Result<Output, ToolError>;
    /// `call`, for a tool that runs work of its own and streams that work's
    /// events up through `call`. Most tools ignore it.
    async fn call_with(&self, ctx: &Ctx, _call: &Call, args: Value) -> Result<Output, ToolError> {
        self.call(ctx, args).await
    }
    /// A read-only wake snapshot source this tool owns (the `wake` tool's
    /// ephemeral registry); the ambient rail reads it without blocking.
    fn wake_status(&self) -> Option<Arc<dyn crate::wake::WakeStatus>> {
        None
    }
}

/// Categories of tool call as the Agent Client Protocol defines them: a fixed
/// list a client uses to pick an icon, which is why this is not the tool's
/// name. Variants are added when a tool needs one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Read,
    Edit,
    Search,
    Execute,
    Fetch,
    #[default]
    Other,
}

/// Presentation hints, so the UI never matches on tool names.
#[derive(Debug, Clone, Copy)]
pub struct Display {
    /// Argument shown on the call line; empty shows the raw arguments.
    pub primary_arg: &'static str,
    /// Lines of output shown under a finished call (0 = collapse to a count).
    pub preview_lines: usize,
}

impl Default for Display {
    fn default() -> Self {
        Self { primary_arg: "", preview_lines: 2 }
    }
}

pub use crate::event::OutputKind;

pub struct Output {
    /// What the model receives.
    pub text: String,
    pub kind: OutputKind,
    /// Machine-readable result for logs and scorers.
    pub data: Option<Value>,
    /// What a program gets in place of `text`, shaped as `Tool::returns`
    /// says; never journaled or shown to the model.
    pub value: Option<Value>,
    /// Images for the model to see; only attached when `Ctx::sees_images`.
    /// The agent keeps their bytes in the blob store, never in the journal.
    pub images: Vec<Image>,
    /// True when an `Execute` tool succeeded as a real verification/command
    /// run (not a background start, failed pipeline stage, or pure read-only
    /// inspection), used by `verify_edits` (#452).
    pub verified: bool,
}

/// The pixels of an [`Output`]: the bytes as read, and what the model is
/// told they are.
pub struct Image {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
    pub name: String,
    pub size: Option<(u32, u32)>,
}

impl Output {
    pub fn plain(text: impl Into<String>) -> Self {
        Self { text: text.into(), kind: OutputKind::Plain, data: None, value: None, images: vec![], verified: false }
    }
    pub fn with_verified(mut self, verified: bool) -> Self {
        self.verified = verified;
        self
    }
    pub fn with_image(mut self, image: Image) -> Self {
        self.images.push(image);
        self
    }
    pub fn with_images(mut self, images: impl IntoIterator<Item = Image>) -> Self {
        self.images.extend(images);
        self
    }
    pub fn with_kind(mut self, kind: OutputKind) -> Self {
        self.kind = kind;
        self
    }
    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }
    pub fn with_value(mut self, value: Value) -> Self {
        self.value = Some(value);
        self
    }
    /// False when the result says the call changed nothing (a listing).
    pub fn changed(&self) -> bool {
        self.data.as_ref().and_then(|d| d.get("changed")).and_then(Value::as_bool).unwrap_or(true)
    }
}

#[derive(Debug, Clone)]
pub struct ToolError {
    /// Prose for the model.
    pub message: String,
    /// Stable code for scorers ("not_found", "ambiguous", "sandbox", …).
    pub code: &'static str,
    pub kind: OutputKind,
    /// Machine-readable detail for logs and scorers, as on `Output`. Boxed,
    /// like `value`, so the error stays small.
    pub data: Option<Box<Value>>,
    /// A failure a program gets as a value rather than an error (a command
    /// that ran and exited non-zero), shaped as `Tool::returns` says.
    pub value: Option<Box<Value>>,
}

impl ToolError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { message: message.into(), code, kind: OutputKind::Plain, data: None, value: None }
    }
    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(Box::new(data));
        self
    }
    pub fn with_value(mut self, value: Value) -> Self {
        self.value = Some(Box::new(value));
        self
    }
    pub fn sandbox(message: String) -> Self {
        Self::new("sandbox", message)
    }
}

impl From<String> for ToolError {
    fn from(message: String) -> Self {
        Self::new("error", message)
    }
}

impl From<&str> for ToolError {
    fn from(message: &str) -> Self {
        Self::new("error", message)
    }
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// A tool's definition as a program sees it (`ctx.tools.describe`, a
/// front's signatures): its definition, with `Tool::returns` under
/// `returns` when it has one. Never sent to a provider.
pub fn program_definition(t: &dyn Tool) -> Value {
    let mut d = t.definition();
    if let (Some(r), Some(o)) = (t.returns(), d.as_object_mut()) {
        o.insert("returns".into(), r);
    }
    d
}

/// The OpenAI function definition around a tool's parameters.
pub fn def(name: &str, description: &str, params: Value) -> Value {
    json!({ "type": "function", "function": { "name": name, "description": description, "parameters": params } })
}

/// A JSON-schema object with these properties and required keys.
pub fn obj(props: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": props, "required": required })
}

/// A string argument, for tools above core (#315).
pub fn arg<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str)
}

/// A non-negative integer argument, given as a number or a numeric string.
pub fn num(a: &Value, k: &str) -> Option<usize> {
    a.get(k).and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).map(|n| n as usize)
}
