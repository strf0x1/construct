//! Authenticated webhook listener shared by the hub (#420) and standalone
//! `construct watch` (#548): `POST /hooks/<route>`, verified before a handler
//! is called, with a body cap, a per-route rate meter and no keep-alive.
//!
//! The design choice: this crate knows nothing about peers or wake triggers.
//! Every decision that needs no handler (method, body, credential, content
//! type, rate) is made here; only a verified event reaches the handler,
//! which decides what it wakes and returns the HTTP outcome.

mod route;
mod server;
mod verify;

pub use route::Route;
pub use server::{Event, Outcome, bind, serve};
