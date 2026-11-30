//! Code mode (#267, ADR 0080): `codemode { code }`, one tool that runs a short
//! JS program over the session's other tools, so a run of calls costs one
//! model round and only the program's answer reaches the model.
//!
//! The design choice: a program is a tool script with no file and no state.
//! It is compiled per call into the same confined runtime, gets the same
//! `ctx.tools` (`tool/bridge.rs`) and is served by the same `host::serve`,
//! so every call it makes goes through the session's catalog, sandbox,
//! permission prompts and journal (`Event::ChildTool` under this call)
//! exactly as a tool script's would. The code is the body of an async
//! function `(ctx, tools, console)`; `tools` is `ctx.tools`, passed on its
//! own because that is what models write.
//!
//! In `only` mode the tool fronts every tool a program may call
//! (`Tool::fronts`): the model is shown `codemode` alone, with those tools
//! as TypeScript signatures in its description (`signature.rs`), and the
//! catalog refuses a direct call to one of them.

use super::bridge::{self, Host};
use super::host::{self, PARALLEL_MAX};
use super::inflight::{self, Inflight};
use super::signature;
use crate::bridge::{Call as Bridged, log_fn, to_json};
use crate::sandbox::{self, Limits};
use construct_core::config::ToolsConfig;
use construct_core::tools::{
    Call, Ctx, Display, Group, Output, Tool, ToolError, def, edit::Edit, glob::Glob, grep::Grep, program_definition,
    read::Read, shell::Shell, write::Write,
};
use rquickjs::{Function, Object};
use serde_json::{Value, json};
use std::rc::Rc;
use std::time::Duration;

/// The most tools one program may call: room for a sweep.
pub const CALLS_MAX: usize = 64;
/// What `console` answers to; each adds a line after the result.
const CONSOLE: [&str; 5] = ["log", "info", "warn", "error", "debug"];

/// What one program may use. Time spent in the tools it calls is not
/// counted (`sandbox::Clock`); the model sees at most the session's output
/// cap, the rest kept in a file (`Ctx::cap_output`).
pub fn limits() -> Limits {
    Limits { memory: 64 << 20, timeout: Duration::from_secs(10), output: 256 << 10 }
}

/// How the model meets code mode (`[tools.codemode] mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Beside the other tools.
    On,
    /// In place of every tool a program may call.
    Only,
}

impl Mode {
    /// `None` for "off", else the mode or why the value is not one.
    pub(crate) fn parse(s: &str) -> Option<Result<Mode, String>> {
        match s {
            "off" => None,
            "on" => Some(Ok(Mode::On)),
            "only" => Some(Ok(Mode::Only)),
            m => Some(Err(format!("{m:?} is not \"off\", \"on\" or \"only\""))),
        }
    }
}

pub(crate) struct CodeMode {
    limits: Limits,
    mode: Mode,
    description: String,
}

impl CodeMode {
    pub const NAME: &str = "codemode";

    pub(crate) fn new(limits: Limits, mode: Mode, cfg: &ToolsConfig) -> Self {
        let lead = match mode {
            Mode::On => {
                "Run a short JavaScript program that calls your other tools and returns only what you need. Use it \
                 to batch work that would otherwise take several calls (read many files, search then read the \
                 hits, run a command per item, filter a long output); the intermediate results stay out of the \
                 conversation."
            }
            Mode::Only => {
                "Run a short JavaScript program that calls your tools and returns only what you need. This is how \
                 you use every tool listed at the end: they are not called directly, only from a program. One \
                 program can do several steps (read many files, search then read the hits, run a command per \
                 item, filter a long output) and the intermediate results stay out of the conversation; a \
                 single call is a one-line program."
            }
        };
        let mut description = format!("{lead}\n{}", usage());
        if mode == Mode::On {
            description.push_str(&format!(
                "\nWhat these tools give a program (`tools.describe(name).returns` is any tool's):\n```ts\n{}```",
                signature::returned(&core_definitions(cfg))
            ));
        }
        Self { limits, mode, description }
    }

    fn schema() -> Value {
        json!({
            "type": "object",
            "properties": { "code": { "type": "string", "description": "The body of an async JavaScript function." } },
            "required": ["code"],
        })
    }
}

/// The program definitions of core's tools, which the model already has
/// beside code mode in `on`, but without what they give a program.
fn core_definitions(cfg: &ToolsConfig) -> Vec<Value> {
    let tools: [&dyn Tool; 5] = [&Shell::new(&cfg.shell), &Edit, &Write, &Grep::named(&cfg.search_name), &Glob];
    tools.into_iter().map(program_definition).collect()
}

/// How to write a program, the same in either mode.
fn usage() -> String {
    let (read, shell) = (Read::NAME, Shell::NAME);
    format!(
        "`code` is the body of an async function: use `await` and `return` at the top level. Call a tool as \
         `await tools.{read}({{ path: \"src/main.rs\" }})` or `await tools.call(\"{read}\", {{ path: \"src/main.rs\" }})`, \
         with the same arguments as calling it directly. A call resolves to what the tool gives a program: a value \
         where its type says so, else its text output as a string. A failed call throws a ToolCallError with \
         `code` and `message`; a `{shell}` command that exits non-zero does not throw: it resolves to \
         `{{ output, exit }}` with its exit code. `tools.list()` names the tools you can call and \
         `tools.describe(name)` gives one's schema, and `returns` when it gives a value.\n\
         Return a string or any JSON value; do not JSON.stringify it. `console.log` lines are added after the \
         result. Calls you start before awaiting them run at the same time (read-only tools together; one that \
         changes things runs alone, after the calls started before it), so start independent calls together \
         and await them with `Promise.allSettled`, which keeps the rest when one fails. There is no fs, \
         network, timers, require or import: everything goes through tools, and each still asks for \
         permission as it would when called directly. At most {CALLS_MAX} tool calls per program, \
         {PARALLEL_MAX} at once."
    )
}

/// The program as a module: its code as the body of the default export, on
/// the first line so error line numbers are the model's own.
fn module(code: &str) -> String {
    format!("export default async function (ctx, tools, console) {{ {code}\n}}\n")
}

/// Compile and run one program on this (blocking) thread: its answer, then
/// its console lines. A failure says what it printed first.
fn run(code: &str, limits: &Limits, host: Host) -> Result<String, String> {
    let compiled = sandbox::compile("codemode.js", &module(code))?;
    let call = Bridged::new(Err("code mode keeps no state".into()), limits.output);
    let clock = host.clock.clone();
    let host = Rc::new(host);
    let out = sandbox::run_clocked(&compiled, limits, &clock, |ctx, ns| {
        let main: Function = ns.get("default")?;
        let inflight = Rc::new(Inflight::new());
        let _clear = inflight.clear_on_drop();
        let tools = bridge::tools_obj(ctx, host.clone(), &inflight)?;
        let c = Object::new(ctx.clone())?;
        c.set("tools", tools.clone())?;
        c.set("log", log_fn(ctx, &call)?)?;
        let console = Object::new(ctx.clone())?;
        for k in CONSOLE {
            console.set(k, log_fn(ctx, &call)?)?;
        }
        let v = inflight::drive(ctx, main.call((c, tools, console))?, &inflight, &host.answers, &host.clock)?;
        if v.is_undefined() {
            return Ok(String::new());
        }
        if let Some(s) = v.as_string() {
            return s.to_string();
        }
        Ok(to_json(ctx, v)?.unwrap_or_default())
    });
    let logs = std::mem::take(&mut call.borrow_mut().logs);
    let printed = if logs.is_empty() { String::new() } else { format!("\n\nconsole:\n{}", logs.join("\n")) };
    match out {
        Ok(v) if v.is_empty() && printed.is_empty() => Ok("(the program returned nothing)".into()),
        Ok(v) => Ok(format!("{v}{printed}").trim_start().to_string()),
        Err(e) => Err(format!("{e}{printed}")),
    }
}

#[async_trait::async_trait]
impl Tool for CodeMode {
    fn name(&self) -> &str {
        Self::NAME
    }
    fn group(&self) -> Group {
        Group::Core
    }
    fn definition(&self) -> Value {
        def(Self::NAME, &self.description, Self::schema())
    }
    /// The program on the call line; its calls are listed under it and its
    /// answer previewed below them.
    fn display(&self) -> Display {
        Display { primary_arg: "code", preview_lines: 4 }
    }
    fn fronts(&self, other: &dyn Tool) -> bool {
        self.mode == Mode::Only && host::reachable(other, Self::NAME)
    }
    fn front_definition(&self, fronted: &[Value]) -> Value {
        let tools = signature::interface(fronted);
        let desc = format!(
            "{}\nThe tools switched on now (`tools.list()` names any others you can call):\n```ts\n{tools}\n```",
            self.description
        );
        def(Self::NAME, &desc, Self::schema())
    }
    async fn call(&self, ctx: &Ctx, args: Value) -> Result<Output, ToolError> {
        self.call_with(ctx, &Call::detached(""), args).await
    }
    async fn call_with(&self, ctx: &Ctx, call: &Call, args: Value) -> Result<Output, ToolError> {
        let Some(code) = args.get("code").and_then(Value::as_str).map(str::to_string) else {
            return Err(ToolError::new("bad_args", "codemode needs `code`: the body of an async JS function"));
        };
        let limits = self.limits;
        let result = host::serve(ctx, call, Self::NAME, CALLS_MAX, move |h| run(&code, &limits, h)).await;
        let text = result.map_err(|e| {
            ToolError::new("program_failed", format!("{e}\n(tool calls the program made before failing did run)"))
        })?;
        Ok(Output::plain(ctx.cap_output(Self::NAME, &text)))
    }
}

#[cfg(test)]
mod tests {
    use super::module;

    #[test]
    fn the_code_starts_on_the_first_line() {
        let m = module("return 1;");
        assert!(m.lines().next().is_some_and(|l| l.ends_with("return 1;")), "{m}");
    }
}
