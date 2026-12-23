//! `construct docs` prints a reference generated from the running binary.

use crate::common::{Env, text};
use serde_json::json;

#[test]
fn docs_settings_print_a_known_keys_doc_class_and_provenance() {
    let env = Env::new("docs-settings", json!({ "steps": [] }));
    let out = env.run_with(&[("CONSTRUCT_MODEL", "chosen-model")], &["docs", "settings"]);
    let body = text(&out);
    assert!(out.status.success(), "{body}");
    assert!(body.starts_with("# Configuration reference"), "{body}");
    let section = body
        .split("## `model`")
        .nth(1)
        .unwrap_or_else(|| panic!("no model section in {body}"))
        .split("## ")
        .next()
        .unwrap_or_default();
    assert!(section.contains("- type: `String`"), "{section}");
    assert!(section.contains("- default: `\"openrouter/free\"`"), "{section}");
    assert!(section.contains("- class: add applies; remove applies"), "{section}");
    assert!(section.contains("- doc: Model id selected in `config.toml`"), "{section}");
    assert!(section.contains("- current: `\"chosen-model\"` (env)"), "{section}");
}

#[test]
fn docs_tools_list_this_builds_groups_and_tools() {
    let env = Env::new("docs-tools", json!({ "steps": [] }));
    let out = env.run(&["docs", "tools"]);
    let body = text(&out);
    assert!(out.status.success(), "{body}");
    assert!(body.contains("## core"), "{body}");
    assert!(body.contains("`read`"), "{body}");
    assert!(body.contains("## web"), "{body}");
}

#[test]
fn docs_mcp_lists_the_entry_fields_and_what_they_open() {
    let env = Env::new("docs-mcp", json!({ "steps": [] }));
    let out = env.run(&["docs", "mcp"]);
    let body = text(&out);
    assert!(out.status.success(), "{body}");
    let section = body
        .split("## `mcp.*.allow_read`")
        .nth(1)
        .unwrap_or_else(|| panic!("no mcp allow_read section in {body}"))
        .split("## ")
        .next()
        .unwrap_or_default();
    assert!(section.contains("- type: `Vec<String>`"), "{section}");
    assert!(section.contains("- default: `[]`"), "{section}");
    assert!(section.contains("- class: add asks; remove applies"), "{section}");
    assert!(section.contains("- doc: Extra paths this server may read"), "{section}");
}

#[test]
fn docs_scripts_renders_the_ctx_api_and_reachable_tool_schemas() {
    let env = Env::new("docs-scripts", json!({ "steps": [] }));
    let out = env.run(&["docs", "scripts"]);
    let body = text(&out);
    assert!(out.status.success(), "{body}");
    assert!(body.starts_with("# Scripts reference"), "{body}");
    assert!(body.contains("interface ToolCtx {"), "{body}");
    assert!(body.contains("interface WakeCtx {"), "{body}");
    assert!(body.contains("interface State {"), "{body}");
    assert!(body.contains("interface Tools {"), "{body}");
    assert!(body.contains("read(args: {"), "{body}");
    assert!(body.contains("path: string;"), "{body}");
    assert!(body.contains("type WakeTools = Pick<Tools,"), "{body}");
    assert!(!body.contains("enable_tools("), "{body}");
    assert!(!body.contains("script(args:"), "{body}");
}
