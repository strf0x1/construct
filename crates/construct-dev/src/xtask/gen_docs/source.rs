//! Reads the config struct fields, their `///` docs, declared types and
//! `Default` owners out of the construct-core sources.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub(super) struct Field {
    pub(super) owner: String,
    /// The schema key (after any `#[serde(rename = "…")]`).
    pub(super) name: String,
    /// The Rust field name used to read the default.
    pub(super) member: String,
    pub(super) ty: String,
    pub(super) doc: String,
}

pub(super) fn source_files(root: &Path) -> Vec<PathBuf> {
    let mut files = vec![
        root.join("crates/construct-core/src/config.rs"),
        root.join("crates/construct-core/src/endpoint/wire.rs"),
        root.join("crates/construct-core/src/providers/mod.rs"),
        root.join("crates/construct-core/src/models/mod.rs"),
    ];
    let mut config_dir = rust_files(&root.join("crates/construct-core/src/config"));
    config_dir.sort();
    files.extend(config_dir);
    files
}

fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                out.extend(rust_files(&path));
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }
    out
}

pub(super) fn parse_source(text: &str) -> (Vec<Field>, BTreeSet<String>) {
    let mut fields = Vec::new();
    let mut defaults = BTreeSet::new();
    let mut owner: Option<String> = None;
    let mut depth: usize = 0;
    let mut pending_doc: Vec<String> = Vec::new();
    let mut pending_default = false;
    let mut pending_rename: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("#[cfg(test)]") {
            break;
        }
        if trimmed.is_empty() {
            pending_doc.clear();
            continue;
        }
        if let Some(current) = owner.clone() {
            if trimmed.starts_with("///") && !trimmed.starts_with("////") {
                let rest = trimmed.strip_prefix("///").unwrap_or("");
                let text = rest.strip_prefix(' ').unwrap_or(rest);
                pending_doc.push(text.trim_end().to_string());
                continue;
            }
            if trimmed.starts_with("#[") {
                if trimmed.starts_with("#[serde(")
                    && let Some(rename) = serde_rename(trimmed)
                {
                    pending_rename = Some(rename);
                }
                continue;
            }
            if trimmed.starts_with("//") {
                continue;
            }
            let opens = trimmed.chars().filter(|&c| c == '{').count();
            let closes = trimmed.chars().filter(|&c| c == '}').count();
            if depth == 1 && trimmed.starts_with('}') {
                owner = None;
                depth = 0;
                pending_doc.clear();
                pending_rename = None;
                pending_default = false;
                continue;
            }
            if depth == 1
                && let Some((member, ty)) = parse_field(trimmed)
            {
                let name = pending_rename.take().unwrap_or_else(|| member.clone());
                fields.push(Field { owner: current, name, member, ty, doc: normalize_doc(&pending_doc) });
                pending_doc.clear();
                continue;
            }
            depth = depth.saturating_add(opens).saturating_sub(closes);
            if depth == 0 {
                owner = None;
                pending_doc.clear();
            }
            continue;
        }
        if trimmed.starts_with("///") {
            pending_doc.clear();
            continue;
        }
        if trimmed.starts_with("#[derive") {
            if trimmed.contains("Default") {
                pending_default = true;
            }
            continue;
        }
        if trimmed.starts_with("#[") {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("impl Default for ") {
            let name: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            if !name.is_empty() {
                defaults.insert(name);
            }
            pending_default = false;
            continue;
        }
        if let Some(name) = parse_struct_head(trimmed) {
            if pending_default {
                defaults.insert(name.clone());
            }
            pending_default = false;
            pending_doc.clear();
            let opens = trimmed.chars().filter(|&c| c == '{').count();
            let closes = trimmed.chars().filter(|&c| c == '}').count();
            if opens > closes {
                owner = Some(name);
                depth = opens - closes;
            }
            continue;
        }
        pending_default = false;
    }
    (fields, defaults)
}

fn serde_rename(attr: &str) -> Option<String> {
    let start = attr.find("rename = \"")? + "rename = \"".len();
    let rest = attr.get(start..)?;
    let end = rest.find('"')?;
    rest.get(..end).map(str::to_string)
}

fn parse_struct_head(line: &str) -> Option<String> {
    let mut rest = line.trim_start();
    if let Some(after) = rest.strip_prefix("pub") {
        rest = after.trim_start();
        if rest.starts_with('(') {
            let end = rest.find(')')?;
            rest = rest.get(end + 1..)?.trim_start();
        }
    }
    let rest = rest.strip_prefix("struct ")?.trim_start();
    let name: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    (!name.is_empty()).then_some(name)
}

fn parse_field(line: &str) -> Option<(String, String)> {
    let mut rest = line.trim();
    if let Some(after) = rest.strip_prefix("pub") {
        rest = after.trim_start();
        if rest.starts_with('(') {
            let end = rest.find(')')?;
            rest = rest.get(end + 1..)?.trim_start();
        }
    }
    let (name, ty) = rest.split_once(':')?;
    let name = name.trim();
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let ty = ty.trim().trim_end_matches(',').trim();
    if ty.is_empty() {
        return None;
    }
    Some((name.to_string(), ty.to_string()))
}

fn normalize_doc(lines: &[String]) -> String {
    lines.iter().map(|line| line.trim()).filter(|line| !line.is_empty()).collect::<Vec<_>>().join(" ")
}
