//! A tool an MCP server listed, as a catalog entry like any native tool.
//!
//! The design choice a reader must know: these exist only once their server
//! has started. The default fixed surface starts every configured server before
//! request one; a custom initial list can start one when the model (or
//! `[tools] initial`) switches its group on. Before that, the server's tools are
//! not in the catalog, and the only trace of them is its line in `enable_tools`.
//!
//! A result's images are attached the way `read` attaches them (ADR 0085,
//! issue #490): sniffed, prepared, decided by the same rules, and the text
//! says what happened so the model is never told it sees what was not sent.

use crate::mcp::content::RawImage;
use crate::mcp::{Manager, RemoteTool, wire_name};
use crate::tools::{self, Ctx, Group, Image, Output, Tool, ToolError};
use serde_json::{Value, json};
use std::sync::Arc;

pub struct McpTool {
    name: String,
    server: String,
    remote: String,
    definition: Value,
    readonly: bool,
    output: Option<Value>,
    manager: Arc<Manager>,
}

impl McpTool {
    pub fn new(manager: &Arc<Manager>, server: &str, t: RemoteTool) -> Self {
        let name = wire_name(server, &t.name);
        let definition = json!({
            "type": "function",
            "function": {
                "name": name,
                "description": crate::text::truncate(&t.description, 1024),
                "parameters": t.schema,
            }
        });
        Self {
            name,
            server: server.to_string(),
            remote: t.name,
            definition,
            readonly: t.readonly,
            output: t.output,
            manager: manager.clone(),
        }
    }
}

#[async_trait::async_trait]
impl Tool for McpTool {
    fn name(&self) -> &str {
        &self.name
    }
    fn group(&self) -> Group {
        Group::Mcp(self.server.clone())
    }
    fn definition(&self) -> Value {
        self.definition.clone()
    }
    fn readonly(&self) -> bool {
        self.readonly
    }
    /// The server's `outputSchema`, when it gave one.
    fn returns(&self) -> Option<Value> {
        self.output.clone()
    }
    async fn call(&self, ctx: &Ctx, args: Value) -> Result<Output, ToolError> {
        let called = self.manager.call(&self.server, &self.remote, args).await.map_err(ToolError::from)?;
        let mut out = Output::plain(called.text);
        if let Some(v) = called.structured.filter(|_| self.output.is_some()) {
            out = out.with_value(v);
        }
        if !called.images.is_empty() {
            attach(ctx, &mut out, called.images);
        }
        Ok(out)
    }
}

/// Attach the images a result carried, and say in the text what happened.
/// The server's mime is a claim and the bytes are the truth, so each image
/// is sniffed before it is decided; only a model that sees images pays the
/// prepare decode. The words follow `read`'s: the model is never told it
/// sees what was not sent.
pub(super) fn attach(ctx: &Ctx, out: &mut Output, images: Vec<RawImage>) {
    let sees = ctx.sees_images();
    let mut kept = vec![];
    let mut skipped = vec![];
    for raw in images {
        let Some(img) = tools::image::sniff(&raw.bytes) else {
            skipped.push(tools::image::Attach::Unsupported);
            continue;
        };
        let prepared = if sees {
            tools::image::prepare(raw.bytes, &img)
        } else {
            tools::image::Prepared::as_is(raw.bytes, img.size)
        };
        match tools::image::Attach::decide(&img, prepared.bytes.len(), sees) {
            tools::image::Attach::Sent => {
                let ext = match img.mime {
                    "image/jpeg" => "jpg",
                    "image/gif" => "gif",
                    _ => "png",
                };
                kept.push(Image {
                    bytes: prepared.bytes,
                    mime: img.mime,
                    name: raw.name.unwrap_or_else(|| format!("image.{ext}")),
                    size: prepared.size,
                });
            }
            attach => skipped.push(attach),
        }
    }
    out.text.push_str("\n\n");
    out.text.push_str(&image_note(kept.len(), &skipped));
    out.images.extend(kept);
}

/// What the result text says about the images, in the plural and singular.
fn image_note(sent: usize, skipped: &[tools::image::Attach]) -> String {
    let count = |n: usize| if n == 1 { "1 image".to_string() } else { format!("{n} images") };
    if skipped.is_empty() {
        return format!("{} attached below for you to see.", count(sent));
    }
    let reasons: Vec<&str> = skipped
        .iter()
        .map(|a| match a {
            tools::image::Attach::Off => "this model does not see images",
            tools::image::Attach::TooBig => "over 5 MB",
            tools::image::Attach::Unsupported => "an unsupported format",
            tools::image::Attach::Sent => unreachable!("a sent image is kept, not skipped"),
        })
        .collect();
    // The reasons are few and repeat; name each once.
    let mut seen: Vec<&str> = vec![];
    for r in &reasons {
        if !seen.contains(r) {
            seen.push(r);
        }
    }
    if sent == 0 {
        return format!("{} not sent: {}.", count(skipped.len()), joined(&seen));
    }
    format!("{} attached below for you to see; {} not sent ({}).", count(sent), count(skipped.len()), joined(&seen))
}

fn joined(reasons: &[&str]) -> String {
    match reasons {
        [one] => (*one).to_string(),
        [first, rest @ ..] => format!("{}{}{}", first, if rest.len() > 1 { ", " } else { " and " }, rest.join(", ")),
        [] => String::new(),
    }
}
