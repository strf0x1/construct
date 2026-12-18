//! Where a new session lands when its selected model's endpoint cannot serve
//! (#563): a machine with a provider that works gets a session on the
//! provider's model instead of a setup box and a "no API key" error. Split
//! from the task loop.

use construct_core::agent::Event;
use construct_core::config::Config;
use construct_core::event::payload::ModelSwitch;
use construct_core::setup::{fallback_model, needs_setup};

/// What a new session's landing found when its selected model's endpoint
/// cannot serve (#563).
pub(crate) enum Landing {
    /// The selection's endpoint serves: build the session as usual.
    Serve,
    /// The selection cannot, but a listed model's endpoint can: `cfg` is left
    /// on that model, and the session is built on it.
    Landed,
    /// No endpoint in the config can serve: the setup box is the way — build
    /// no session and raise no error. A machine that is not set up yet gets
    /// the box, not a failure about a key it never declared.
    NoSession,
}

/// Land a new session on the first model whose endpoint can serve when the
/// selected one cannot (#563): a machine with a working provider opens no
/// setup box and throws no "no API key" error, and the session asks the
/// provider that can answer.
pub(crate) fn land_new_session(cfg: &mut Config) -> Landing {
    if cfg.endpoint().reachable() {
        return Landing::Serve;
    }
    if needs_setup(cfg) {
        return Landing::NoSession;
    }
    match fallback_model(cfg) {
        Some(sel) if cfg.select_model(&sel).is_ok() => Landing::Landed,
        // A provider serves but lists no model to land on: build as usual and
        // let the request's error name the selection.
        _ => Landing::Serve,
    }
}

/// The notice a landed session announces (#563): UI-only, like the errors
/// the task loop sends — the session's head row already carries the model.
pub(crate) fn landed_notice(cfg: &Config) -> Event {
    Event::Model(ModelSwitch {
        model: cfg.model.clone(),
        provider: cfg.provider_name(),
        context_window: cfg.context_window,
        max_tokens: cfg.max_tokens,
        effort: Default::default(),
    })
}
