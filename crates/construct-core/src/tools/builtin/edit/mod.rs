//! edit: exact-text replacement through `replace::replace_batch`. The
//! replacement itself is a plain function, also used to patch skills, and is
//! the one editor (the hashline family lost the bench and was removed, ADR 0059).

pub mod replace;

use super::fs::{display, encoding_error, is_utf16};
use crate::sandbox::{Policy, open};
use crate::tools::{Ctx, Display, Group, Output, OutputKind, Tool, ToolError, ToolKind, arg, def, obj};
use serde_json::{Value, json};

pub struct Edit;

impl Edit {
    pub const NAME: &str = "edit";
}

#[async_trait::async_trait]
impl Tool for Edit {
    fn name(&self) -> &'static str {
        Self::NAME
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Edit
    }
    fn group(&self) -> Group {
        Group::Core
    }
    fn definition(&self) -> Value {
        def(
            Self::NAME,
            "Replace exact text in a file. Provide edits: [{ old_text, new_text, replace_all? }] for one call with several disjoint replacements, or the legacy old_string/new_string/replace_all pair. Each edit must match once against the original file (copy from read output without the line-number prefix) unless replace_all is set. Tolerates quote/dash and trailing-whitespace differences.",
            obj(
                json!({
                    "path": { "type": "string" },
                    "edits": {
                        "type": "array",
                        "items": obj(
                            json!({
                                "old_text": { "type": "string" },
                                "new_text": { "type": "string" },
                                "replace_all": { "type": "boolean" }
                            }),
                            &["old_text", "new_text"],
                        )
                    },
                    "old_string": { "type": "string" },
                    "new_string": { "type": "string" },
                    "replace_all": { "type": "boolean" }
                }),
                &["path"],
            ),
        )
    }
    fn display(&self) -> Display {
        Display { primary_arg: "path", preview_lines: 8 }
    }
    fn returns(&self) -> Option<Value> {
        Some(obj(
            json!({
                "path": { "type": "string" },
                "diff": { "type": "string", "description": "A compact unified diff of the change" }
            }),
            &["path", "diff"],
        ))
    }
    async fn call(&self, ctx: &Ctx, a: Value) -> Result<Output, ToolError> {
        let policy = ctx.can_write(Self::NAME, &a, "path").await?;
        run(ctx, &policy, &a)
    }
}

fn parse_edits<'a>(a: &'a Value) -> Result<Vec<replace::EditSpec<'a>>, ToolError> {
    if let Some(arr) = a.get("edits").and_then(Value::as_array) {
        if arr.is_empty() {
            return Err(ToolError::new("no_change", "edits is empty; use write to create or overwrite a file"));
        }
        return arr
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let old = e
                    .get("old_text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::new("no_change", format!("edit {}: old_text is required", i + 1)))?;
                let new = e
                    .get("new_text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::new("no_change", format!("edit {}: new_text is required", i + 1)))?;
                let all = e.get("replace_all").and_then(Value::as_bool).unwrap_or(false);
                Ok(replace::EditSpec { old, new, all })
            })
            .collect();
    }
    let old = arg(a, "old_string").ok_or("old_string is required")?;
    let new = arg(a, "new_string").ok_or("new_string is required")?;
    let all = a.get("replace_all").and_then(Value::as_bool).unwrap_or(false);
    Ok(vec![replace::EditSpec { old, new, all }])
}

fn run(ctx: &Ctx, policy: &Policy, a: &Value) -> Result<Output, ToolError> {
    let path = ctx.resolve_path(arg(a, "path").ok_or("path is required")?);
    let edits = parse_edits(a)?;
    let bytes = open::read_file(policy, &path)?;
    let shown = path.display().to_string();
    if is_utf16(&bytes) {
        return Err(encoding_error(&shown, true));
    }
    let text = String::from_utf8(bytes).map_err(|_| encoding_error(&shown, false))?;
    let updated = replace::replace_batch(&text, &edits)?;
    // Compute the diff before writing: any failure leaves the file unchanged.
    let diff = diff_summary(&text, &updated)?;
    open::write_file(policy, &path, updated.as_bytes())?;
    ctx.mark_read(&path);
    let value = json!({ "path": display(ctx.cwd(), &path), "diff": diff });
    Ok(Output::plain(format!("edited {}\n{diff}", path.display())).with_kind(OutputKind::Diff).with_value(value))
}

/// A compact unified diff so the model (and the UI) can see what changed.
/// Computed before the write; an empty diff is an internal error, not a
/// success.
pub fn diff_summary(before: &str, after: &str) -> Result<String, ToolError> {
    let diff = similar::TextDiff::from_lines(before, after);
    let groups = diff.grouped_ops(1);
    let mut out = String::new();
    for group in groups.iter().take(6) {
        for op in group {
            for change in diff.iter_changes(op) {
                let sign = match change.tag() {
                    similar::ChangeTag::Delete => '-',
                    similar::ChangeTag::Insert => '+',
                    similar::ChangeTag::Equal => ' ',
                };
                let line = change.value().trim_end_matches('\n');
                out.push_str(&format!("{sign}{}\n", crate::text::truncate(line, 240)));
            }
        }
        out.push_str("…\n");
    }
    if groups.len() > 6 {
        out.push_str(&format!("[… diff truncated: showing 6 of {} hunks]\n", groups.len()));
    }
    let out = if out.len() > 4000 {
        format!("{}\n[… diff truncated at 4000 of {} bytes]", crate::text::head(&out, 4000), out.len())
    } else {
        out
    };
    if out.trim().is_empty() {
        return Err(ToolError::new("no_change", "edit produced no diff"));
    }
    Ok(out)
}
