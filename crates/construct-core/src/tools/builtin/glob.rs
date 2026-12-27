//! glob: find files by pattern, newest first, honouring .gitignore.

use super::blocking_value;
use super::fs::{display, walker};
use super::unsearched::{must_exist, no_files};
use crate::sandbox::Policy;
use crate::tools::{Ctx, Display, Group, Output, Tool, ToolError, ToolKind, arg, def, obj};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::SystemTime;

const GLOB_MAX: usize = 200;

pub struct Glob;

impl Glob {
    pub const NAME: &str = "glob";
}

#[async_trait::async_trait]
impl Tool for Glob {
    fn name(&self) -> &'static str {
        Self::NAME
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Search
    }
    fn group(&self) -> Group {
        Group::Core
    }
    fn definition(&self) -> Value {
        def(
            Self::NAME,
            "Find files by glob pattern (e.g. src/**/*.rs), newest first. Respects .gitignore.",
            obj(json!({ "pattern": { "type": "string" }, "path": { "type": "string" } }), &["pattern"]),
        )
    }
    fn readonly(&self) -> bool {
        true
    }
    fn display(&self) -> Display {
        Display { primary_arg: "pattern", ..Display::default() }
    }
    fn returns(&self) -> Option<Value> {
        Some(obj(
            json!({
                "paths": { "type": "array", "items": { "type": "string" }, "description": format!("Newest first, at most {GLOB_MAX}") },
                "total": { "type": "integer", "description": "How many files matched" }
            }),
            &["paths", "total"],
        ))
    }
    async fn call(&self, ctx: &Ctx, a: Value) -> Result<Output, ToolError> {
        let policy = ctx.can_read(Self::NAME, &a, "path").await?;
        blocking_value(ctx, || run(ctx, &policy, &a))
    }
}

fn run(ctx: &Ctx, policy: &Policy, a: &Value) -> Result<(String, Value), ToolError> {
    let pattern = arg(a, "pattern").ok_or("pattern is required")?;
    let root = arg(a, "path").map(|p| ctx.resolve_path(p)).unwrap_or_else(|| ctx.cwd().to_path_buf());
    let pat =
        if pattern.contains('/') || pattern.starts_with("**") { pattern.to_string() } else { format!("**/{pattern}") };
    let set =
        globset::GlobBuilder::new(&pat).literal_separator(true).build().map_err(|e| e.to_string())?.compile_matcher();
    must_exist(&root)?;
    let hidden = pattern.starts_with('.');
    let mut hits: Vec<(SystemTime, PathBuf)> = Vec::new();
    for e in walker(&root, hidden, policy).build().flatten() {
        if !e.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let rel = e.path().strip_prefix(&root).unwrap_or(e.path());
        if set.is_match(rel) {
            let m = e.metadata().ok().and_then(|m| m.modified().ok()).unwrap_or(SystemTime::UNIX_EPOCH);
            hits.push((m, e.path().to_path_buf()));
        }
    }
    hits.sort_by_key(|h| std::cmp::Reverse(h.0));
    let n = hits.len();
    let paths: Vec<String> = hits.into_iter().take(GLOB_MAX).map(|(_, p)| display(ctx.cwd(), &p)).collect();
    let value = json!({ "paths": paths, "total": n });
    if n == 0 {
        return Ok((no_files(policy, hidden), value));
    }
    let mut out = paths;
    if n > GLOB_MAX {
        out.push(format!("… {n} matches, showing the {GLOB_MAX} most recently modified"));
    }
    Ok((out.join("\n"), value))
}
