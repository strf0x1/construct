//! `/rail` slash-command handling: toggle the ambient rail on wide terminals.

use super::App;
use crate::overlays::rail;
use crate::theme;
use crate::transcript::Item;
use construct_core::tools::Catalog;

impl App {
    pub(crate) fn on_rail_msg(&mut self, msg: rail::Msg) {
        match msg {
            rail::Msg::Watched(w) => self.rail.set_watched(w),
        }
    }

    pub(crate) fn rail_ticking(&self) -> bool {
        let ephemeral = self.catalog.as_deref().map(Catalog::wake_snapshots).unwrap_or_default();
        self.rail.ticking(&ephemeral)
    }

    pub(super) fn rail_command(&mut self, arg: &str) {
        match arg {
            "" => {
                let on = !self.rail.on();
                self.rail.set_on(on);
                let (color, text) =
                    if on { (theme::ACCENT, "ambient rail on") } else { (theme::DIM, "ambient rail off") };
                self.transcript.push(Item::Notice(color, text.into()));
            }
            "on" => {
                self.rail.set_on(true);
                self.transcript.push(Item::Notice(theme::ACCENT, "ambient rail on".into()));
            }
            "off" => {
                self.rail.set_on(false);
                self.transcript.push(Item::Notice(theme::DIM, "ambient rail off".into()));
            }
            _ => self.transcript.push(Item::Notice(theme::YELLOW, "usage: /rail [on|off]".into())),
        }
    }
}
