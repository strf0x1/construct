//! construct-core: the engine of a lean, self-improving agent harness. An
//! OpenAI-compatible streaming loop with in-process tools, capped memory and
//! agent-written skills and a background learning pass. The
//! `construct` binary is a thin composition root over this library
//! (`crates/construct`); the TUI front end lives in `crates/construct-tui`.

pub mod acp;
pub mod agent;
pub mod base64;
pub mod blobs;
pub mod budget;
pub mod clock;
pub mod compact;
pub mod config;
pub mod config_edit;
pub mod context;
pub mod docs;
pub mod doctor;
pub mod endpoint;
pub mod event;
pub mod github;
pub mod gitstate;
pub mod guard;
pub mod home;
pub mod http;
pub mod hub_state;
pub mod jev;
pub mod jobs;
pub mod journal;
pub mod learn;
#[cfg(unix)]
pub mod lifeline;
pub mod llm;
pub mod lock;
pub mod manifest;
pub mod mcp;
pub mod memory;
pub mod models;
pub mod permission;
pub mod project;
pub mod prompt;
pub mod providers;
pub mod repair;
pub mod sandbox;
pub mod secrets;
pub mod sessions;
pub mod setup;
pub mod skills;
pub mod sudo;
pub mod sysinfo;
pub mod text;
pub mod tools;
pub mod trace;
pub mod wake;
