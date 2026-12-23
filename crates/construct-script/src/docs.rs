//! Generated TypeScript declarations for `construct docs scripts` and the
//! built-in `construct` skill's `reference/scripts` (#584, ADR 0102).
//!
//! The design choice: every bridge object (`State`, `ToolCtx`, `WakeCtx`,
//! `Tools`, `ToolCallError`, `WakeEvent`, `WakeOptions`) is rendered from the
//! same member tables the QuickJS bridge binds at runtime, and every reachable
//! tool method is rendered from the session's `Catalog` through `signature.rs`.
//! Nothing here keeps a second hand-written list of bridge functions or tools.

use crate::bridge::{Member, STATE_MEMBERS, WAKE_CTX_MEMBERS};
use crate::tool::{
    TOOL_CALL_ERROR_MEMBERS, TOOL_CTX_MEMBERS, TOOLS_OWN_MEMBERS, callable_tools, is_own_tool_method, tool_methods,
    wake_tool_names,
};
use crate::wake::event::{EVENT_FIELDS, WAKE_OPTIONS_FIELDS};
use construct_core::config::ToolsConfig;
use construct_core::tools::Catalog;
use serde_json::Value;
use std::collections::HashSet;
use std::fmt::Write;

/// Render the `scripts` reference topic as Markdown with TypeScript declarations
/// for the `ctx` bridge and every reachable tool in `catalog`.
pub(crate) fn render(cfg: &ToolsConfig, catalog: &Catalog) -> String {
    let callable = callable_tools(Some(catalog), "");
    let method_defs: Vec<Value> =
        callable.iter().filter(|(name, _)| !is_own_tool_method(name)).map(|(_, def)| def.clone()).collect();
    let method_names: HashSet<&str> =
        callable.iter().filter(|(name, _)| !is_own_tool_method(name)).map(|(name, _)| name.as_str()).collect();

    let mut out = String::from("# Scripts reference\n\n");
    out.push_str(
        "Generated from this binary's QuickJS bridge and active tool catalog. \
         Scripts run inside a confined QuickJS runtime with no filesystem, network, timers, \
         `require` or `import`: every interaction goes through `ctx`.\n\n\
         - **Tool script** (`.construct/scripts/tools/<name>.js`): \
           `export const meta: ToolMeta` and `export async function run(args, ctx: ToolCtx)`.\n\
         - **Wake filter** (`.construct/scripts/wakes/<name>.js`): \
           `export const wake: WakeConfig` and `export async function onEvent(event: WakeEvent, ctx: WakeCtx)`.\n\n\
         ```ts\n",
    );

    out.push_str(concat!(
        "/** Exported as `export const meta: ToolMeta` by a tool script. */\n",
        "interface ToolMeta {\n",
        "  /** Optional; if present, must match the script's filename without `.js`. */\n",
        "  name?: string;\n",
        "  /** Shown to the model as the tool's description (required, non-empty). */\n",
        "  description: string;\n",
        "  /** JSON Schema with `type: \"object\"`; defaults to `{ type: \"object\", properties: {} }`. */\n",
        "  schema?: { type: \"object\"; properties?: Record<string, unknown>; required?: string[] };\n",
        "}\n\n",
        "/** Exported as `export const wake: WakeConfig` by a wake filter. */\n",
        "interface WakeConfig {\n",
        "  /** Trigger name(s) this filter handles, or `\"*\"` for all triggers. */\n",
        "  on: string | string[];\n",
        "  /** Default session lane: `\"fresh\"`, `\"dedicated\"`, `\"dedicated:<lane>\"`, or `\"shared\"`. */\n",
        "  session?: string;\n",
        "  /** Minimum duration between wakes this script passes (for example `\"10s\"`, `\"5m\"`). */\n",
        "  cooldown?: string;\n",
        "}\n\n",
        "/** Shape returned by `ctx.tools.describe(name)`. */\n",
        "interface ToolDefinition {\n",
        "  type: \"function\";\n",
        "  function: { name: string; description: string; parameters: Record<string, unknown> };\n",
        "  returns?: Record<string, unknown>;\n",
        "}\n\n",
    ));

    write_interface(&mut out, "ToolCallError extends Error", TOOL_CALL_ERROR_MEMBERS);
    write_interface(&mut out, "State", STATE_MEMBERS);
    write_interface(&mut out, "WakeEvent", EVENT_FIELDS);
    write_interface(&mut out, "WakeOptions", WAKE_OPTIONS_FIELDS);
    write_interface(&mut out, "ToolCtx", TOOL_CTX_MEMBERS);
    write_interface(&mut out, "WakeCtx", WAKE_CTX_MEMBERS);

    out.push_str("interface Tools {\n");
    write_members(&mut out, TOOLS_OWN_MEMBERS);
    out.push_str(&tool_methods(&method_defs));
    out.push_str("}\n\n");

    let mut wake_keys: Vec<String> = TOOLS_OWN_MEMBERS.iter().map(|m| json_string(m.name)).collect();
    for name in wake_tool_names(cfg) {
        if method_names.contains(name.as_str()) {
            wake_keys.push(json_string(&name));
        }
    }
    let _ = writeln!(out, "/** Read-only subset of `Tools` available to wake scripts. */");
    let _ = writeln!(out, "type WakeTools = Pick<Tools, {}>;", wake_keys.join(" | "));
    out.push_str("```\n");
    out
}

fn write_interface(out: &mut String, header: &str, members: &[Member]) {
    let _ = writeln!(out, "interface {header} {{");
    write_members(out, members);
    out.push_str("}\n\n");
}

fn write_members(out: &mut String, members: &[Member]) {
    for member in members {
        if !member.doc.is_empty() {
            let _ = writeln!(out, "  /** {} */", member.doc.replace("*/", "*\\/"));
        }
        let _ = writeln!(out, "  {};", member.signature);
    }
}

fn json_string(s: &str) -> String {
    Value::String(s.to_string()).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::{Call, wake_ctx};
    use crate::tool::{Host, Inflight, tool_ctx, tool_error, tools_obj};
    use crate::wake::event::event_json;
    use construct_core::jobs::Jobs;
    use construct_core::tools::{
        Ctx as ToolRuntimeCtx, Deck, Group, Output, Tool, ToolError, ToolSource, ToolSources, def, obj,
    };
    use construct_core::wake::{SessionPolicy, WakeEvent, WakeTrust};
    use rquickjs::{Context, Object, Runtime};
    use serde_json::json;
    use std::collections::BTreeSet;
    use std::rc::Rc;
    use std::sync::Arc;

    fn object_keys<'js>(ctx: &rquickjs::Ctx<'js>, obj: Object<'js>) -> BTreeSet<String> {
        let keys_fn: rquickjs::Function = ctx.eval("(o) => Object.keys(o)").unwrap();
        let keys: Vec<String> = keys_fn.call((obj,)).unwrap();
        keys.into_iter().collect()
    }

    fn member_names(members: &[Member]) -> BTreeSet<String> {
        members.iter().map(|m| m.name.to_string()).collect()
    }

    #[test]
    fn every_live_bridge_function_is_declared_in_generated_docs() {
        let rt = Runtime::new().unwrap();
        let js = Context::full(&rt).unwrap();
        let cfg = ToolsConfig::default();
        let catalog = Catalog::build(&cfg, None).unwrap();
        let rendered = render(&cfg, &catalog);

        js.with(|ctx| {
            let call = Call::new(Err("test".into()), 4096);
            let inflight = Rc::new(Inflight::new());
            let _clear = inflight.clear_on_drop();
            let host = Rc::new(Host::idle());

            // Tool role: `ctx`, `ctx.state`, `ctx.tools`
            let tctx = tool_ctx(&ctx, &call, host.clone(), &inflight).unwrap();
            let tctx_keys = object_keys(&ctx, tctx.clone());
            assert_eq!(tctx_keys, member_names(TOOL_CTX_MEMBERS), "ToolCtx keys must match registry");

            let state_obj: Object = tctx.get("state").unwrap();
            let state_keys = object_keys(&ctx, state_obj);
            assert_eq!(state_keys, member_names(STATE_MEMBERS), "State keys must match registry");

            let tools: Object = tctx.get("tools").unwrap();
            let tools_keys = object_keys(&ctx, tools);
            assert_eq!(tools_keys, member_names(TOOLS_OWN_MEMBERS), "Tools built-in keys must match registry");

            // Wake role: `ctx` (`wake_ctx` + `tools` as attached by `wake::run`)
            let wctx = wake_ctx(&ctx, &call).unwrap();
            wctx.set("tools", tools_obj(&ctx, host.clone(), &inflight).unwrap()).unwrap();
            let wctx_keys = object_keys(&ctx, wctx.clone());
            assert_eq!(wctx_keys, member_names(WAKE_CTX_MEMBERS), "WakeCtx keys must match registry");

            let wstate: Object = wctx.get("state").unwrap();
            assert_eq!(object_keys(&ctx, wstate), member_names(STATE_MEMBERS));

            // ToolCallError own properties match the registry 1-to-1.
            let err_val = tool_error(&ctx, "read", "io", "boom").unwrap();
            let err_keys = object_keys(&ctx, err_val.into_object().unwrap());
            assert_eq!(err_keys, member_names(TOOL_CALL_ERROR_MEMBERS), "ToolCallError keys must match registry");

            // Every single registered bridge member signature must appear in the rendered output.
            for list in [STATE_MEMBERS, TOOL_CTX_MEMBERS, WAKE_CTX_MEMBERS, TOOLS_OWN_MEMBERS, TOOL_CALL_ERROR_MEMBERS]
            {
                for m in list {
                    assert!(rendered.contains(m.signature), "missing {:?} in:\n{rendered}", m.signature);
                }
            }
        });

        // WakeEvent fields match `event_json` 1-to-1.
        let sample = WakeEvent {
            id: "w1".into(),
            trigger: "disk".into(),
            source_kind: "cli".into(),
            source_name: "cli".into(),
            dedup_key: None,
            summary: "hi".into(),
            data: json!({}),
            occurred_at: 1,
            session: SessionPolicy::Dedicated("disk".into()),
            trust: WakeTrust::Trusted,
            prompt: None,
            learn: false,
            notes: vec![],
            looked: vec![],
        };
        let ev_keys: BTreeSet<String> = event_json(&sample).as_object().unwrap().keys().cloned().collect();
        assert_eq!(ev_keys, member_names(EVENT_FIELDS), "WakeEvent keys must match event_json");
        for m in EVENT_FIELDS.iter().chain(WAKE_OPTIONS_FIELDS) {
            assert!(rendered.contains(m.signature), "missing {:?} in:\n{rendered}", m.signature);
        }
    }

    struct DummyScriptTool;

    #[async_trait::async_trait]
    impl Tool for DummyScriptTool {
        fn name(&self) -> &str {
            "my_script_tool"
        }
        fn group(&self) -> Group {
            Group::Scripts
        }
        fn definition(&self) -> Value {
            def("my_script_tool", "A script tool", obj(json!({}), &[]))
        }
        async fn call(&self, _ctx: &ToolRuntimeCtx, _args: Value) -> Result<Output, ToolError> {
            Ok(Output::plain("ok"))
        }
    }

    struct DummySource;

    impl ToolSource for DummySource {
        fn tools(&self, _cfg: &ToolsConfig, _deck: &Deck, _jobs: &Jobs) -> anyhow::Result<Vec<Arc<dyn Tool>>> {
            Ok(vec![Arc::new(DummyScriptTool)])
        }
    }

    #[test]
    fn reachable_tool_schemas_are_rendered_and_scripts_are_excluded() {
        let cfg = ToolsConfig::default();
        let sources = ToolSources::default().with(DummySource);
        let catalog = Catalog::build_extended(&cfg, None, &Deck::default(), &sources).unwrap();
        let rendered = render(&cfg, &catalog);

        // Known core tools appear with their schemas and typed returns.
        assert!(rendered.contains("read(args: {"), "{rendered}");
        assert!(rendered.contains("path: string;"), "{rendered}");
        assert!(rendered.contains("bash(args: {"), "{rendered}");
        assert!(rendered.contains("command: string;"), "{rendered}");
        assert!(rendered.contains("exit?: number;"), "{rendered}");

        // `enable_tools` and `Group::Scripts` tools are unreachable from scripts.
        assert!(!rendered.contains("enable_tools("), "{rendered}");
        assert!(!rendered.contains("my_script_tool("), "{rendered}");

        // WakeTools includes read-only core tools only, never bash/edit/write.
        let wake_line = rendered.lines().find(|l| l.starts_with("type WakeTools =")).expect("WakeTools line");
        assert!(wake_line.contains("\"read\"") && wake_line.contains("\"grep\"") && wake_line.contains("\"glob\""));
        assert!(!wake_line.contains("\"bash\"") && !wake_line.contains("\"edit\"") && !wake_line.contains("\"write\""));
    }
}
