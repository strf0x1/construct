//! The reference `construct docs` prints, generated from the running binary:
//! settings from the `Config` schema and doc table, tools from the catalog the
//! manifest sees, and the `[mcp.<name>]` fields from the same schema.
//!
//! The design choice: every word comes from the derive, the `///` comments
//! and `config::class`; nothing here keeps a second list of keys or tools.

use crate::config::Config;
use crate::config::class::{Class, Place, UNKNOWN, class_for, place};
use crate::config::schema;
use crate::tools::{Catalog, Group, ToolSources};
use serde_json::Value as JsonValue;

/// The topic name for the generated scripts reference (#584).
pub const TOPIC_SCRIPTS: &str = "scripts";
/// The built-in skill `file` path for the generated scripts reference (#584).
pub const REFERENCE_SCRIPTS: &str = "reference/scripts";

/// The topic names `construct docs` accepts.
pub const TOPICS: &[&str] = &["settings", "tools", "mcp", TOPIC_SCRIPTS];

/// One topic's output, shared by `construct docs` and the built-in skill's
/// `reference/<topic>`. `catalog` is needed for `tools` and `scripts`.
pub fn topic(topic: &str, cfg: &Config, catalog: Option<&Catalog>, sources: &ToolSources) -> Result<String, String> {
    match topic {
        "settings" => Ok(settings(cfg)),
        "mcp" => Ok(mcp()),
        "tools" => {
            let catalog = catalog.ok_or_else(|| "the tools reference needs the session's tool catalog".to_string())?;
            Ok(tools(cfg, catalog, sources.features()))
        }
        TOPIC_SCRIPTS => {
            let catalog =
                catalog.ok_or_else(|| "the scripts reference needs the session's tool catalog".to_string())?;
            sources
                .script_docs(&cfg.tools, catalog)
                .ok_or_else(|| "the scripts reference needs a build with the `script` feature".to_string())
        }
        other => Err(format!("unknown docs topic {other:?}; choose one of {}", TOPICS.join(", "))),
    }
}

/// The short index `construct docs` prints with no topic.
pub fn index() -> String {
    let mut out = String::from("# construct docs\n\n");
    out.push_str("Print a reference built from this binary:\n\n");
    out.push_str("- `settings` — every config key, type, default, doc, class and current value\n");
    out.push_str("- `tools` — the tools and groups this build and config provide\n");
    out.push_str("- `mcp` — the `[mcp.<name>]` fields and what each one opens\n");
    out.push_str("- `scripts` — the `ctx` API and reachable tool schemas as TypeScript declarations\n");
    out
}

/// The settings reference for `cfg`'s current values and provenance.
pub fn settings(cfg: &Config) -> String {
    let mut out = String::from("# Configuration reference\n\n");
    out.push_str(
        "Generated from this binary's `Config` schema. `class` says what an agent edit to \
         `config.toml` does: `applies` is written without asking, `asks` prompts with the diff, \
         `refused` is never written. `default` is `Config::default()`; `current` is this \
         process's value and the layer that set it.\n\n",
    );
    let (nodes, _) = schema::nodes::<Config>();
    let current = serde_json::to_value(cfg).ok();
    for (path, node) in &nodes {
        if node.field.is_none() {
            continue;
        }
        let Some((ty, doc)) = schema::resolve(&nodes, path) else { continue };
        let default = schema::default_value(path);
        let concrete = !path.split('.').any(|seg| seg == "*" || seg == "[]");
        let current_value = current.as_ref().and_then(|v| lookup_json(v, path));
        out.push_str(&format!("## `{path}`\n\n"));
        out.push_str(&format!("- type: `{ty}`\n"));
        out.push_str(&format!("- default: {}\n", format_value(default.as_ref())));
        out.push_str(&format!("- class: {}\n", class_line(path)));
        out.push_str(&format!("- doc: {doc}\n"));
        if concrete {
            let shown = current_value.or(default.as_ref());
            let layer = cfg.provenance.get(path).copied().unwrap_or(if shown.is_some() { "default" } else { "—" });
            out.push_str(&format!("- current: {} ({layer})\n\n", format_value(shown)));
        } else {
            out.push_str("- current: — (per entry)\n\n");
        }
    }
    out
}

/// The `[mcp.<name>]` fields and what each one opens.
pub fn mcp() -> String {
    let mut out = String::from("# MCP reference\n\n");
    out.push_str(
        "Each `[mcp.<name>]` entry configures either a stdio MCP server (`command`, started inside \
         the tool sandbox) or a remote Streamable HTTP / SSE MCP server (`url`). \
         Adding or changing an entry asks the user; removing one applies.\n\n",
    );
    let (nodes, _) = schema::nodes::<Config>();
    for (path, node) in &nodes {
        if node.field.is_none() || !(path == "mcp" || path.starts_with("mcp.")) {
            continue;
        }
        let Some((ty, doc)) = schema::resolve(&nodes, path) else { continue };
        let default = schema::default_value(path);
        out.push_str(&format!("## `{path}`\n\n"));
        out.push_str(&format!("- type: `{ty}`\n"));
        out.push_str(&format!("- default: {}\n", format_value(default.as_ref())));
        out.push_str(&format!("- class: {}\n", class_line(path)));
        out.push_str(&format!("- doc: {doc}\n\n"));
    }
    out
}

/// The tools and groups in this build and config, as the manifest sees them.
pub fn tools(cfg: &Config, catalog: &Catalog, features: &[&str]) -> String {
    let mut out = String::from("# Tools\n\n");
    out.push_str(&format!(
        "This build's features: {}.\n\n",
        if features.is_empty() {
            "none".to_string()
        } else {
            features.iter().map(|f| format!("`{f}`")).collect::<Vec<_>>().join(", ")
        }
    ));
    out.push_str(&format!(
        "Configured `[tools] disabled`: {}; `[tools] initial`: {}.\n\n",
        list(&cfg.tools.disabled),
        list(&cfg.tools.initial)
    ));
    let servers: Vec<&str> = cfg.mcp.keys().map(String::as_str).collect();
    let initial = Group::initial(&cfg.tools.initial, &servers).unwrap_or_default();
    let names = catalog.names();
    for group in catalog.groups() {
        out.push_str(&format!(
            "## {}{}\n\n",
            group.label(),
            if initial.contains(&group) || group == Group::Core { " (initial)" } else { "" }
        ));
        for name in &names {
            if catalog.group_of(name).as_ref() != Some(&group) {
                continue;
            }
            let description = catalog
                .get(name)
                .and_then(|tool| {
                    let definition = tool.definition();
                    definition
                        .get("function")
                        .and_then(|f| f.get("description"))
                        .and_then(JsonValue::as_str)
                        .map(str::to_string)
                })
                .unwrap_or_default();
            if description.is_empty() {
                out.push_str(&format!("- `{name}`\n"));
            } else {
                out.push_str(&format!("- `{name}` — {}\n", description.replace('\n', " ")));
            }
        }
        out.push('\n');
    }
    if !servers.is_empty() {
        out.push_str("Configured MCP servers start lazily; see `construct docs mcp`.\n");
    }
    out
}

/// The `(path, struct, field)` entries in the `Config` schema, for the
/// generated doc table.
pub fn config_fields() -> Result<Vec<(String, String, String)>, String> {
    let (nodes, done) = schema::nodes::<Config>();
    done?;
    let mut fields = Vec::new();
    for (path, node) in nodes {
        if let Some((owner, field)) = node.field {
            fields.push((path, owner, field));
        }
    }
    Ok(fields)
}

fn list(items: &[String]) -> String {
    if items.is_empty() {
        "none".to_string()
    } else {
        items.iter().map(|item| format!("`{item}`")).collect::<Vec<_>>().join(", ")
    }
}

fn class_line(path: &str) -> String {
    let segments: Vec<&str> = path.split('.').collect();
    if let Some(class) = class_for(&segments) {
        return format!("add {}; remove {}", verb(class.add), verb(class.remove));
    }
    match place(&segments) {
        Place::Table => "table (set its keys individually)".into(),
        Place::Unit(class) => format!("add {}; remove {}", verb(class.add), verb(class.remove)),
        Place::Unknown => format!("add {}; remove {}", verb(UNKNOWN.add), verb(UNKNOWN.remove)),
    }
}

fn verb(class: Class) -> &'static str {
    match class {
        Class::Inert => "applies",
        Class::Grant { .. } => "asks",
        Class::Locked => "refused",
    }
}

fn lookup_json<'a>(value: &'a JsonValue, path: &str) -> Option<&'a JsonValue> {
    let mut current = value;
    for segment in path.split('.') {
        if segment == "*" || segment == "[]" {
            return None;
        }
        current = current.as_object()?.get(segment)?;
    }
    Some(current)
}

fn format_value(value: Option<&JsonValue>) -> String {
    match value {
        None | Some(JsonValue::Null) => "—".into(),
        Some(JsonValue::String(text)) => format!("`{text:?}`"),
        Some(JsonValue::Bool(flag)) => format!("`{flag}`"),
        Some(JsonValue::Number(number)) => format!("`{number}`"),
        Some(JsonValue::Array(items)) => format_array(items),
        Some(JsonValue::Object(map)) if map.is_empty() => "`{}`".into(),
        Some(JsonValue::Object(_)) => "`{ ... }`".into(),
    }
}

fn format_array(items: &[JsonValue]) -> String {
    let shown: Vec<String> = items
        .iter()
        .take(6)
        .map(|item| match item {
            JsonValue::String(text) => format!("{text:?}"),
            JsonValue::Bool(flag) => flag.to_string(),
            JsonValue::Number(number) => number.to_string(),
            JsonValue::Null => "null".into(),
            _ => "{ ... }".into(),
        })
        .collect();
    let more =
        if items.len() > shown.len() { format!(", ... ({} more)", items.len() - shown.len()) } else { String::new() };
    format!("`[{}{more}]`", shown.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_defaults_come_from_the_entry_type() {
        assert_eq!(schema::default_value("mcp.*.network"), Some(JsonValue::Bool(true)));
        assert_eq!(schema::default_value("mcp.*.command"), Some(JsonValue::String(String::new())));
    }

    #[test]
    fn settings_show_a_concrete_key_with_its_doc_and_class() {
        let mut cfg = Config::default();
        cfg.provenance.insert("model".into(), "file");
        let text = settings(&cfg);
        let section = text.split("## `model`").nth(1).unwrap().split("## ").next().unwrap();
        assert!(section.contains("- class: add applies; remove applies"), "{section}");
        assert!(section.contains("Model id selected"), "{section}");
        assert!(section.contains("(file)"), "{section}");
    }
}
