//! read: a text file with line numbers, or a directory listing; an image
//! file is described, with its path and size in the result's data, and its
//! pixels attached for a model that sees images (ADR 0085).

use super::fs::{encoding_error, is_utf16};
use super::{blocking, image};
use crate::sandbox::{Policy, open, secret_files};
use crate::tools::{Ctx, Display, Group, Image, Output, Tool, ToolError, ToolKind, arg, def, num, obj};
use serde_json::{Value, json};
use std::path::Path;

pub(super) const READ_LINES: usize = 2000;
pub(super) const LINE_MAX: usize = 2000;
/// Room kept under the result cap for read's closing line.
const FOOTER: usize = 120;

/// Rows from line `offset` on, up to the result cap: a file bigger than a
/// small window pages (offset) instead of losing its middle to `cap_output`.
/// The first row always goes in. Returns the page and its last line number.
pub(super) fn page(ctx: &Ctx, offset: usize, rows: impl Iterator<Item = String>) -> (String, usize) {
    ctx.page_output(offset, FOOTER, rows)
}

pub struct Read;

impl Read {
    pub const NAME: &str = "read";
}

#[async_trait::async_trait]
impl Tool for Read {
    fn name(&self) -> &'static str {
        Self::NAME
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Read
    }
    fn group(&self) -> Group {
        Group::Core
    }
    fn definition(&self) -> Value {
        def(
            Self::NAME,
            "Read a text file with line numbers (or list a directory). Reads up to 2000 lines; use offset/limit for more.",
            obj(
                json!({
                    "path": { "type": "string" },
                    "offset": { "type": "integer", "description": "1-based first line" },
                    "limit": { "type": "integer" }
                }),
                &["path"],
            ),
        )
    }
    fn readonly(&self) -> bool {
        true
    }
    fn display(&self) -> Display {
        Display { primary_arg: "path", preview_lines: 0 }
    }
    async fn call(&self, ctx: &Ctx, a: Value) -> Result<Output, ToolError> {
        if let Some(raw) = arg(&a, "path").filter(|p| !p.trim().is_empty()) {
            let path = ctx.resolve_path(raw);
            if let Some(target) = ctx.config_target(&path) {
                return super::config_file::read(ctx, &a, &target);
            }
            let policy = ctx.policy();
            if policy.is_dotenv_denied(&path) {
                return blocking(ctx, || run_dotenv_keys(ctx, &policy, &path, &a));
            }
        }
        let policy = ctx.can_read(Self::NAME, &a, "path").await?;
        // The walk borrows ctx, so use block_in_place rather than spawn_blocking.
        tokio::task::block_in_place(|| run(ctx, &policy, &a))
    }
}

fn run(ctx: &Ctx, policy: &Policy, a: &Value) -> Result<Output, ToolError> {
    let path = ctx.resolve_path(arg(a, "path").ok_or("path is required")?);
    let meta = open::metadata(policy, &path)?;
    if meta.is_dir() {
        return Ok(Output::plain(ctx.cap_output("out", &list_dir(policy, &path)?)));
    }
    let bytes = open::read_file(policy, &path)?;
    if let Some(img) = image::sniff(&bytes) {
        let shown = ctx.shows_images() && img.mime == image::DRAWN;
        let sees = ctx.sees_images();
        let len = bytes.len();
        // Only a model that sees images needs prepared bytes: the decode is
        // the cost, and a model that sees none gets the words either way.
        let prepared = if sees { image::prepare(bytes, &img) } else { image::Prepared::as_is(bytes, img.size) };
        let attach = image::Attach::decide(&img, prepared.bytes.len(), sees);
        let (text, data) = image::describe(&path, len, &img, shown, attach, Some(&prepared));
        let out = Output::plain(text).with_data(data);
        if attach != image::Attach::Sent {
            return Ok(out);
        }
        let name = path.display().to_string();
        return Ok(out.with_image(Image { bytes: prepared.bytes, mime: img.mime, name, size: prepared.size }));
    }
    if is_utf16(&bytes) {
        return Err(encoding_error(&path.display().to_string(), true));
    }
    if bytes.iter().take(8192).any(|&b| b == 0) {
        return Err(format!("{} looks binary ({} bytes); not shown", path.display(), bytes.len()).into());
    }
    let out = numbered(ctx, &String::from_utf8_lossy(&bytes), a);
    ctx.mark_read(&path);
    Ok(Output::plain(ctx.cap_output("out", &out)))
}

/// `text` with line numbers, from `offset` for `limit` lines, paged to the
/// result cap.
pub(super) fn numbered(ctx: &Ctx, text: &str, a: &Value) -> String {
    let offset = num(a, "offset").unwrap_or(1).max(1);
    let limit = num(a, "limit").unwrap_or(READ_LINES);
    let total = text.lines().count();
    let rows = text.lines().enumerate().skip(offset - 1).take(limit).map(|(i, line)| {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let line = if line.len() > LINE_MAX {
            format!("{} [… line truncated at {LINE_MAX} of {} bytes]", crate::text::head(line, LINE_MAX), line.len())
        } else {
            line.to_string()
        };
        format!("{:>5}\t{line}\n", i + 1)
    });
    let (mut out, shown_end) = page(ctx, offset, rows);
    if total == 0 {
        out.push_str("(empty file)");
    } else if shown_end < total {
        out.push_str(&format!("… {total} lines total; showing {offset}-{shown_end}. Use offset to read more.\n"));
    }
    out
}

pub(super) fn list_dir(policy: &Policy, path: &Path) -> Result<String, ToolError> {
    let mut names = open::list_dir(policy, path)?;
    names.sort();
    Ok(format!("{} is a directory:\n{}", path.display(), names.join("\n")))
}

/// Keys-only view of a denied `.env*` file inside an allowed read root (#450):
/// variable names only (`KEY=<redacted>`), comments and multiline values
/// stripped, never calling `ctx.mark_read`.
fn run_dotenv_keys(ctx: &Ctx, policy: &Policy, path: &Path, a: &Value) -> Result<String, ToolError> {
    let keys = secret_files::read_dotenv_keys(policy, path).map_err(ToolError::sandbox)?;
    let header = format!(
        "[sandbox: {} is a secret file — showing variable names only; values and comments are redacted]\n",
        path.display()
    );
    if keys.is_empty() {
        return Ok(format!("{header}(no variables defined)"));
    }
    let offset = num(a, "offset").unwrap_or(1).max(1);
    let limit = num(a, "limit").unwrap_or(READ_LINES);
    let total = keys.len();
    let rows = keys.into_iter().skip(offset - 1).take(limit).map(|k| format!("{k}=<redacted>\n"));
    let (mut body, shown_end) = page(ctx, offset, rows);
    if shown_end < total {
        body.push_str(&format!("… {total} keys total; showing {offset}-{shown_end}. Use offset to read more.\n"));
    }
    Ok(format!("{header}{body}"))
}
