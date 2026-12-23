//! The first-run setup box's App-side handlers (#516): opening it starts a
//! background probe, and a probe or provider-add result updates the box and
//! config without blocking the UI path.

use super::App;
use crate::overlays::setup::Setup;
use crate::theme;
use crate::transcript::Item;
use crate::worker::SetupMsg;
use construct_core::config::Config;
use std::time::Instant;

impl App {
    /// Open the setup box and ask for a fresh probe of the local servers (#516).
    /// The first frame is already up; the probe fills the box when it lands.
    pub(crate) fn open_setup(&mut self) {
        self.setup = Some(Setup::open(&[], true));
        if let Some(tx) = self.setup_tx.clone() {
            tokio::spawn(async move {
                let found = construct_core::setup::probe_local().await;
                let probed: Vec<(String, String, usize)> =
                    found.iter().map(|(c, f)| (c.name.to_string(), c.url.to_string(), f.models.len())).collect();
                let _ = tx.send(SetupMsg::Probed(probed));
            });
        }
    }

    /// Background probing landed: fill the open box (or drop the result).
    pub(crate) fn on_setup_probe(&mut self, probed: &[(String, String, usize)]) {
        if let Some(s) = self.setup.as_mut() {
            s.set_probed(probed);
        }
    }

    /// A provider add finished (#516): reload the config so the box and the
    /// picker see the new provider, and say what happened.
    pub(crate) fn on_setup_result(&mut self, result: Result<(String, usize), String>) {
        match result {
            Ok((name, models)) => {
                if let Ok(paths) = construct_core::config::Paths::resolve()
                    && let Ok(mut fresh) = Config::load_in(&paths, &self.cwd)
                {
                    construct_core::llm::overlay::lay_lists(&mut fresh, &paths);
                    // The reload is for the picker's lists, not the selection:
                    // the running session may be on a model the file does not
                    // name — a landing (#563) — so keep what it runs.
                    let model = self.cfg.model.clone();
                    self.cfg = fresh;
                    let _ = self.cfg.select_model(&model);
                }
                let models = if models == 1 { "1 model".to_string() } else { format!("{models} models") };
                let text = format!("added {name} · {models} · /model to switch");
                self.toast = Some((text.clone(), theme::GREEN, Instant::now()));
                self.transcript.push(Item::Notice(theme::GREEN, text));
            }
            Err(msg) => {
                self.toast = Some((msg.clone(), theme::RED, Instant::now()));
                self.transcript.push(Item::Notice(theme::RED, msg));
            }
        }
    }
}
