//! The file tools at construct's own `config.toml` (#555, ADR 0098): `read`
//! and the content search see it with secrets hidden, and `edit` and
//! `write` hand their result to the broker instead of the disk.
//!
//! The design choice: the result of an edit says what became of each
//! setting (applied, approved, denied, refused and why), which is how the
//! model learns what it may change: from the system, not a list in a prompt.

use crate::config_edit::{NOTICE, Report, Target};
use crate::tools::{Ctx, Output, ToolError};
use serde_json::{Value, json};

/// `read` of a settings file: the view, with line numbers.
pub(super) fn read(ctx: &Ctx, a: &Value, target: &Target) -> Result<Output, ToolError> {
    let view = ctx.config_view(target, true)?;
    if view.is_empty() {
        return Ok(Output::plain("(empty file: config.toml doesn't exist yet; write it to create it)"));
    }
    Ok(Output::plain(ctx.cap_output("out", &super::read::numbered(ctx, &view, a))))
}

/// The broker's report as a tool result: an error when nothing was written,
/// so the model can't mistake a refusal for a change.
pub(super) fn settled(report: Report) -> Result<Output, ToolError> {
    if !report.effective {
        return Err(ToolError::new("config", report.text));
    }
    let mut out = Output::plain(report.text);
    if let Some(notice) = report.notice {
        out = out.with_data(json!({ NOTICE: notice }));
    }
    Ok(out)
}
