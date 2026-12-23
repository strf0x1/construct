//! Tool definitions as TypeScript, for code mode's `only` description
//! (ADR 0080): the tools a program may call, written as the methods of the
//! `tools` object it gets, so the model sees each one's arguments in the
//! language it is writing.
//!
//! The design choice: a signature carries everything the function
//! definition did (the tool's description, each field's description,
//! which fields are required), so hiding the tools from the model loses
//! nothing it would have read. A tool that declares what a program gets
//! (`Tool::returns`, under `returns` in its program definition) returns
//! `Promise<T>` of that schema; any other returns its text,
//! `Promise<string>`. A schema shape with no TypeScript reading is
//! `unknown`, never an error.

use serde_json::Value;
use std::fmt::Write;

/// How deep nested objects are written out before `unknown`.
const DEPTH_MAX: usize = 4;

/// `interface Tools { ... }` for these program definitions
/// (`tools::program_definition`).
pub(crate) fn interface(defs: &[Value]) -> String {
    format!("interface Tools {{\n{}}}", methods(defs))
}

/// Method declarations for `defs`, indented one level for an `interface` body.
pub(crate) fn methods(defs: &[Value]) -> String {
    let mut out = String::new();
    for d in defs {
        let Some(f) = d.get("function") else { continue };
        let Some(name) = f.get("name").and_then(Value::as_str) else { continue };
        if let Some(desc) = f.get("description").and_then(Value::as_str) {
            doc(&mut out, desc, 1);
        }
        let args = f.get("parameters").map(|p| ty(p, 1, 0)).unwrap_or_else(|| "{}".into());
        let _ = writeln!(out, "  {}(args: {args}): Promise<{}>;", key(name), returns(d));
    }
    out
}

/// What a call of the tool `def` describes resolves to.
fn returns(def: &Value) -> String {
    def.get("returns").map(|r| ty(r, 1, 0)).unwrap_or_else(|| "string".into())
}

/// `name: T` lines for the tools among `defs` that declare `returns`, for
/// code mode beside the other tools, whose definitions the model already
/// has.
pub(crate) fn returned(defs: &[Value]) -> String {
    let mut out = String::new();
    for d in defs.iter().filter(|d| d.get("returns").is_some()) {
        let Some(name) = d.pointer("/function/name").and_then(Value::as_str) else { continue };
        let _ = writeln!(out, "{}: {};", key(name), returns(d));
    }
    out
}

/// A JSDoc comment at `level`, its text kept whole.
fn doc(out: &mut String, text: &str, level: usize) {
    let pad = "  ".repeat(level);
    let text = text.trim().replace("*/", "*\\/");
    if text.is_empty() {
        return;
    }
    if !text.contains('\n') {
        let _ = writeln!(out, "{pad}/** {text} */");
        return;
    }
    let _ = writeln!(out, "{pad}/**");
    for line in text.lines() {
        let _ = writeln!(out, "{pad} * {line}");
    }
    let _ = writeln!(out, "{pad} */");
}

/// A property or method name, quoted unless it is an identifier.
fn key(name: &str) -> String {
    let ident = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    if ident { name.to_string() } else { Value::String(name.into()).to_string() }
}

/// The TypeScript type of `schema`, an object's fields indented to `level`.
fn ty(schema: &Value, level: usize, depth: usize) -> String {
    if depth > DEPTH_MAX {
        return "unknown".into();
    }
    if let Some(c) = schema.get("const") {
        return c.to_string();
    }
    if let Some(e) = schema.get("enum").and_then(Value::as_array) {
        return union(e.iter().map(Value::to_string));
    }
    for k in ["anyOf", "oneOf"] {
        if let Some(alts) = schema.get(k).and_then(Value::as_array) {
            return union(alts.iter().map(|a| ty(a, level, depth + 1)));
        }
    }
    match schema.get("type") {
        Some(Value::Array(ts)) => union(ts.iter().filter_map(Value::as_str).map(|t| named(t, schema, level, depth))),
        Some(Value::String(t)) => named(t, schema, level, depth),
        _ if schema.get("properties").is_some() => object(schema, level, depth),
        _ => "unknown".into(),
    }
}

/// The type for one JSON-schema type name.
fn named(t: &str, schema: &Value, level: usize, depth: usize) -> String {
    match t {
        "string" => "string".into(),
        "integer" | "number" => "number".into(),
        "boolean" => "boolean".into(),
        "null" => "null".into(),
        "array" => {
            let item = schema.get("items").map(|i| ty(i, level, depth + 1)).unwrap_or_else(|| "unknown".into());
            if item.contains(' ') && !item.starts_with('{') { format!("({item})[]") } else { format!("{item}[]") }
        }
        "object" => object(schema, level, depth),
        _ => "unknown".into(),
    }
}

/// An object type: its fields one per line with their descriptions, `?`
/// on those not required; with no fields, a record.
fn object(schema: &Value, level: usize, depth: usize) -> String {
    let props = schema.get("properties").and_then(Value::as_object).filter(|p| !p.is_empty());
    let Some(props) = props else {
        return match schema.get("additionalProperties") {
            Some(v @ Value::Object(_)) => format!("Record<string, {}>", ty(v, level, depth + 1)),
            _ => "Record<string, unknown>".into(),
        };
    };
    let required: Vec<&str> =
        schema.get("required").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    let pad = "  ".repeat(level + 1);
    let mut out = String::from("{\n");
    for (name, p) in props {
        let mut desc = p.get("description").and_then(Value::as_str).unwrap_or_default().to_string();
        if let Some(d) = p.get("default") {
            let _ = write!(desc, "{}(default {d})", if desc.is_empty() { "" } else { " " });
        }
        doc(&mut out, &desc, level + 1);
        let opt = if required.contains(&name.as_str()) { "" } else { "?" };
        let _ = writeln!(out, "{pad}{}{opt}: {};", key(name), ty(p, level + 1, depth + 1));
    }
    out.push_str(&"  ".repeat(level));
    out.push('}');
    out
}

fn union(parts: impl Iterator<Item = String>) -> String {
    let mut seen: Vec<String> = Vec::new();
    for p in parts {
        if !seen.contains(&p) {
            seen.push(p);
        }
    }
    if seen.is_empty() { "unknown".into() } else { seen.join(" | ") }
}

#[cfg(test)]
mod tests {
    use super::interface;
    use serde_json::json;

    fn def(name: &str, desc: &str, params: serde_json::Value) -> serde_json::Value {
        json!({ "type": "function", "function": { "name": name, "description": desc, "parameters": params } })
    }

    #[test]
    fn a_tool_becomes_a_method_with_its_fields_and_docs() {
        let d = def(
            "read",
            "Read a file.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Where" },
                    "limit": { "type": "integer", "default": 200 },
                    "mode": { "type": "string", "enum": ["a", "b"] },
                    "tags": { "type": "array", "items": { "type": ["string", "null"] } },
                },
                "required": ["path"],
            }),
        );
        let ts = interface(&[d]);
        let want = "interface Tools {\n  /** Read a file. */\n  read(args: {\n    /** Where */\n    path: string;\n    /** (default 200) */\n    limit?: number;\n    mode?: \"a\" | \"b\";\n    tags?: (string | null)[];\n  }): Promise<string>;\n}";
        assert_eq!(ts, want);
    }

    #[test]
    fn a_tool_that_declares_returns_resolves_to_that_type() {
        let mut d = def("glob", "", json!({ "type": "object", "properties": {} }));
        d["returns"] = json!({
            "type": "object",
            "properties": {
                "paths": { "type": "array", "items": { "type": "string" } },
                "hits": { "type": "array", "items": { "type": "object", "properties": { "n": { "type": "integer" } } } },
            },
            "required": ["paths"],
        });
        let plain = def("read", "", json!({ "type": "object", "properties": {} }));
        let ts = interface(&[d.clone(), plain.clone()]);
        assert!(
            ts.contains("): Promise<{\n    paths: string[];\n    hits?: {\n      n?: number;\n    }[];\n  }>;"),
            "{ts}"
        );
        assert!(ts.contains("read(args: Record<string, unknown>): Promise<string>;"), "{ts}");
        let lines = super::returned(&[d, plain]);
        assert!(lines.starts_with("glob: {\n") && !lines.contains("read"), "{lines}");
    }

    #[test]
    fn odd_names_are_quoted_and_comments_cannot_end_early() {
        let d = def("srv__do-it", "multi\nline */ desc", json!({ "type": "object", "properties": {} }));
        let ts = interface(&[d]);
        assert!(ts.contains("\"srv__do-it\"(args: Record<string, unknown>): Promise<string>;"), "{ts}");
        assert!(ts.contains("   * line *\\/ desc\n"), "{ts}");
    }

    #[test]
    fn deep_or_unknown_shapes_are_unknown() {
        let mut s = json!({ "type": "string" });
        for _ in 0..8 {
            s = json!({ "type": "object", "properties": { "x": s } });
        }
        let ts =
            interface(&[def("deep", "", s), def("odd", "", json!({ "type": "object", "properties": { "f": {} } }))]);
        assert!(ts.contains("x?: unknown;"), "{ts}");
        assert!(ts.contains("f?: unknown;"), "{ts}");
    }
}
