//! `/rail` slash-command handling: toggle the ambient rail on wide terminals.

use super::App;
use crate::theme;
use crate::transcript::Item;

impl App {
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
