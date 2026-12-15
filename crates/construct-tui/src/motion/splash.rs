//! The splash's motion, whatever the logo. On its first splash frame the app
//! hands over the drawn logo's intro (`crate::logo`), effects keyed by the
//! part indices below, which `App::splash` records in `App::rows`. They play
//! only while the splash shows; the first real block drops what is left,
//! so nothing plays over the transcript as the splash leaves (ADR 0095).

use super::{Motion, Target};
use tachyonfx::Effect;

/// The splash's parts, as `App::splash` records them.
pub(crate) const TITLE: usize = 0;
pub(crate) const TAGLINE: usize = 1;
pub(crate) const RULE: usize = 2;
pub(crate) const ROWS: usize = 3;
pub(crate) const HINTS: usize = 4;
/// The title with a margin all round, for effects that start off the logo.
pub(crate) const HALO: usize = 5;
/// From the top of the splash to the row under the title: room to fall.
pub(crate) const SKY: usize = 6;
/// A lockup's emblem and wordmark (empty for a logo without them).
pub(crate) const EMBLEM: usize = 7;
pub(crate) const WORD: usize = 8;
/// The ◆ that opens the tagline.
pub(crate) const MARK: usize = 9;
pub(crate) const PARTS: usize = 10;

impl Motion {
    /// Play a logo's intro over the splash.
    pub(crate) fn splash_intro(&mut self, fx: Vec<(usize, Effect)>) {
        if !self.on {
            return;
        }
        self.wake();
        self.splash_drop();
        self.fx.extend(fx.into_iter().map(|(k, e)| (Target::Splash(k), e)));
    }

    /// Play the tagline's turn into what was learned. It goes first, so the
    /// intro's tagline entrance reveals the claim it shows until it turns.
    pub(crate) fn splash_turn(&mut self, fx: Effect) {
        if !self.on {
            return;
        }
        self.wake();
        self.fx.insert(0, (Target::Splash(TAGLINE), fx));
    }

    /// Drop the splash's effects: the art they were made for is gone.
    pub(crate) fn splash_drop(&mut self) {
        self.fx.retain(|(t, _)| !matches!(t, Target::Splash(_)));
    }
}

#[cfg(test)]
mod tests {
    use super::super::Place;
    use super::*;
    use crate::theme;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::style::Style;
    use std::time::Instant;
    use tachyonfx::{Interpolation, fx};

    /// The parts of a small splash: title "LOGO" at row 3, hints at row 6.
    fn places() -> Vec<Place> {
        let mut p = vec![Place::default(); PARTS];
        p[TITLE] = Place { left: 4, start: 3, len: 1, width: 4 };
        p[HALO] = Place { left: 0, start: 1, len: 4, width: 12 };
        p[HINTS] = Place { left: 4, start: 6, len: 1, width: 4 };
        p
    }

    fn splash(b: &mut Buffer) {
        *b = Buffer::empty(Rect::new(0, 0, 20, 10));
        b.set_string(4, 3, "LOGO", Style::new().fg(theme::ACCENT));
        b.set_string(4, 6, "keys", Style::new().fg(theme::FAINT));
    }

    fn turn(b: &mut Buffer) {
        *b = Buffer::empty(Rect::new(0, 0, 20, 10));
        b.set_string(0, 8, "› hi", Style::new());
    }

    fn frame(m: &mut Motion, b: &mut Buffer, ms: u64, on_splash: bool) {
        if on_splash {
            splash(b)
        } else {
            turn(b)
        }
        m.last = Instant::now() - std::time::Duration::from_millis(ms);
        let rows = if on_splash { places() } else { vec![] };
        m.transcript(b, &rows, 0, 0, 10, on_splash);
    }

    fn intro() -> Vec<(usize, Effect)> {
        vec![(TITLE, fx::fade_from_fg(super::super::WHITE, (200, Interpolation::Linear)))]
    }

    #[test]
    fn a_block_mid_intro_drops_it() {
        let mut m = Motion::new(true);
        m.splash_intro(intro());
        let mut b = Buffer::empty(Rect::new(0, 0, 1, 1));
        frame(&mut m, &mut b, 20, true);
        frame(&mut m, &mut b, 16, false);
        assert!(m.fx.is_empty(), "nothing left to draw over the transcript");
        assert_eq!(b[(4, 3)].symbol(), " ");
    }

    #[test]
    fn off_queues_nothing() {
        let mut m = Motion::new(false);
        m.splash_intro(intro());
        assert!(!m.running());
    }
}
