//! construct's script layer (ADR 0079, #417): one confined QuickJS runtime,
//! one capability-scoped Host Bridge (`ctx`) and one hot-reload lifecycle,
//! shared by every script role: wake scripts (`WakeScripts`, a
//! `WakeFilter`) and the operator's tool scripts (`ToolScripts`, a
//! `ToolSource` whose tools reload at a turn's start, plus a project's own
//! tools and wake filters once a person approves them through the `script`
//! tool, #436), and Code Mode (`codemode`, #267, `[tools.codemode]`), a
//! program with no file run on the same `ctx.tools`. Learned tool scripts
//! (#186) build on the same `sandbox`, `bridge` and `reload`. The operator can push, list and remove a running peer's wake or tool scripts from the hub
//! (`push`, #421, #548). Every role runs under its `[script]` ceilings (#436).
//!
//! The design choice: this crate sits above the engine behind the binary's
//! `script` feature, so `construct-core`, `lean` and bare peers never link
//! QuickJS. Core only offers the `WakeFilter` seam.

mod bridge;
mod docs;
mod propose;
mod push;
mod reload;
pub mod sandbox;
mod state;
mod tool;
mod wake;

pub use reload::Status;
pub use sandbox::Limits;
pub use tool::{PARALLEL_MAX, ToolScripts, WakeTools};
pub use wake::{EVENT_FAILED, NOTE_CLASS, RELOAD_FAILED, WakeScripts};
