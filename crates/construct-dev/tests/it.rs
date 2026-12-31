//! The crate's one integration-test binary: every end-to-end test in this
//! directory is a module here, so the lib links once, not once per file.
//! `autotests = false` means a new file is not run until it is listed; the
//! `docs` gate in `cargo xtask check` fails until it is. Filter with
//! `cargo test -p construct-dev --test it <file>::`, e.g. `jobs::`.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers outside #[test] fns fail the test by panicking"
)]

mod common;

#[path = "acp.rs"]
mod acp;
#[path = "acp_keys.rs"]
mod acp_keys;
#[path = "acp_live.rs"]
mod acp_live;
#[path = "acp_payloads.rs"]
mod acp_payloads;
#[path = "budget.rs"]
mod budget;
#[path = "catalog.rs"]
mod catalog;
#[path = "code_mode.rs"]
mod code_mode;
#[path = "compaction.rs"]
mod compaction;
#[path = "composer.rs"]
mod composer;
#[path = "config_edit.rs"]
mod config_edit;
#[path = "crash_sweep.rs"]
mod crash_sweep;
#[path = "deck.rs"]
mod deck;
#[path = "deck_control.rs"]
mod deck_control;
#[path = "deck_github.rs"]
mod deck_github;
#[path = "docs.rs"]
mod docs;
#[path = "doctor.rs"]
mod doctor;
#[path = "drive_frames.rs"]
mod drive_frames;
#[path = "e2e.rs"]
mod e2e;
#[path = "files.rs"]
mod files;
#[path = "git_proxy.rs"]
mod git_proxy;
#[path = "git_state.rs"]
mod git_state;
#[path = "github_broker.rs"]
mod github_broker;
#[path = "honest_results.rs"]
mod honest_results;
#[path = "hub.rs"]
mod hub;
#[path = "hub_scripts.rs"]
mod hub_scripts;
mod hub_service;
#[path = "inspector.rs"]
mod inspector;
#[path = "jobs.rs"]
mod jobs;
#[path = "join.rs"]
mod join;
#[path = "learning.rs"]
mod learning;
mod lifeline;
#[path = "mcp.rs"]
mod mcp;
#[path = "mcp_http.rs"]
mod mcp_http;
#[path = "mcp_oauth.rs"]
mod mcp_oauth;
#[path = "models.rs"]
mod models;
#[path = "notes.rs"]
mod notes;
#[path = "optchat.rs"]
mod optchat;
#[path = "peer_acp.rs"]
mod peer_acp;
#[path = "peer_install.rs"]
mod peer_install;
#[path = "peer_llm.rs"]
mod peer_llm;
#[path = "peer_restart.rs"]
mod peer_restart;
#[path = "peer_tool.rs"]
mod peer_tool;
#[path = "peer_tui.rs"]
mod peer_tui;
#[path = "peer_wakes.rs"]
mod peer_wakes;
#[path = "permission.rs"]
mod permission;
#[path = "permissions_classifier.rs"]
mod permissions_classifier;
#[path = "permissions_mode.rs"]
mod permissions_mode;
#[path = "pictures.rs"]
mod pictures;
#[path = "prompt_view.rs"]
mod prompt_view;
#[path = "providers.rs"]
mod providers;
#[path = "proxy.rs"]
mod proxy;
#[path = "rail.rs"]
mod rail;
#[path = "reasoning.rs"]
mod reasoning;
#[path = "recovery.rs"]
mod recovery;
#[path = "sandbox_fallback.rs"]
mod sandbox_fallback;
#[path = "sandbox_memory.rs"]
mod sandbox_memory;
#[path = "sandbox_signals.rs"]
mod sandbox_signals;
#[path = "script_tools.rs"]
mod script_tools;
#[path = "script_wakes.rs"]
mod script_wakes;
#[path = "secret_boundary.rs"]
mod secret_boundary;
#[path = "sessions.rs"]
mod sessions;
#[path = "slash.rs"]
mod slash;
#[path = "snapshots.rs"]
mod snapshots;
#[path = "special_files.rs"]
mod special_files;
#[path = "splash.rs"]
mod splash;
#[path = "stamp.rs"]
mod stamp;
#[path = "stream.rs"]
mod stream;
#[path = "sudo_broker.rs"]
mod sudo_broker;
#[path = "tls.rs"]
mod tls;
#[path = "turn.rs"]
mod turn;
#[path = "upgrade.rs"]
mod upgrade;
#[path = "vision.rs"]
mod vision;
#[path = "wake_files.rs"]
mod wake_files;
#[path = "wake_tool.rs"]
mod wake_tool;
#[path = "wakes.rs"]
mod wakes;
#[path = "webhook_wakes.rs"]
mod webhook_wakes;
#[path = "workspace.rs"]
mod workspace;
