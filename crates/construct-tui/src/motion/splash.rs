//! The splash's motion, whatever the logo. On its first splash frame the app
//! hands over the drawn logo's intro (`crate::logo`), effects keyed by the
//! part indices below, which `App::splash` records in `App::rows`. They play
//! only while the splash shows; the first real block drops what is left.
//! A logo may also have an exit, played the other way round: once its intro
//! has run out, the splash as drawn is kept each frame, and when a block
//! replaces it the exit plays that copy over the new frame, painting blank
//! cells only, like an answered panel's ghost. A resumed session's blocks
//! arrive while the intro still runs, so a resume never plays an exit.

use super::{Motion, Target};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::Rect;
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

/// The splash as it last stood: its cells row-major, `width` wide, where the
/// title sat among them, and the launch's seed.
#[derive(Clone)]
pub(crate) struct Kept {
    pub(crate) cells: Vec<Cell>,
    pub(crate) width: u16,
    pub(crate) title: Rect,
    pub(crate) seed: u64,
}

/// A logo's exit: an effect over the rect its `Kept` came from.
pub(crate) type Exit = fn(Kept) -> Effect;

/// An armed exit, and the splash kept for it (with the rect it came from).
pub(super) struct Leaving {
    exit: Exit,
    seed: u64,
    kept: Option<(Rect, Kept)>,
}

impl Motion {
    /// Play a logo's intro over the splash, and arm its exit.
    pub(crate) fn splash_intro(&mut self, fx: Vec<(usize, Effect)>, exit: Option<Exit>, seed: u64) {
        if !self.on {
            return;
        }
        self.wake();
        self.splash_drop();
        self.fx.extend(fx.into_iter().map(|(k, e)| (Target::Splash(k), e)));
        self.leaving = exit.map(|exit| Leaving { exit, seed, kept: None });
    }

    /// Play the tagline's turn into what was learned. It goes first, so the
    /// intro's tagline entrance reveals the claim it shows until it turns;
    /// a splash kept for the exit before it is stale.
    pub(crate) fn splash_turn(&mut self, fx: Effect) {
        if !self.on {
            return;
        }
        self.wake();
        self.fx.insert(0, (Target::Splash(TAGLINE), fx));
        if let Some(l) = self.leaving.as_mut() {
            l.kept = None;
        }
    }

    /// Drop the splash's effects: the art they were made for is gone.
    pub(crate) fn splash_drop(&mut self) {
        self.fx.retain(|(t, _)| !matches!(t, Target::Splash(_)));
        self.leaving = None;
    }

    /// First in a frame: the splash just went, so play the exit over the
    /// copy kept of it.
    pub(super) fn splash_leave(&mut self, splash: bool) {
        let Some(l) = self.leaving.as_mut().filter(|_| !splash) else { return };
        if let Some((rect, kept)) = l.kept.take() {
            let exit = (l.exit)(kept);
            self.wake();
            self.fx.push((Target::Fixed(rect), exit));
        }
    }

    /// Last in a splash frame: once the intro has run out, keep the splash
    /// as drawn, from the top of its halo to the bottom of its hints, full
    /// width. `at` says where a part is on screen.
    pub(super) fn splash_keep(&mut self, buf: &Buffer, splash: bool, at: impl Fn(usize) -> Option<Rect>) {
        let intro_done = !self.fx.iter().any(|(t, _)| matches!(t, Target::Splash(_)));
        let Some(l) = self.leaving.as_mut().filter(|_| splash && intro_done) else { return };
        let (Some(halo), Some(hints), Some(title)) = (at(HALO), at(HINTS), at(TITLE)) else { return };
        let a = buf.area;
        let rect = Rect::new(a.x, halo.y, a.width, hints.bottom().saturating_sub(halo.y)).intersection(a);
        let cells = rect.positions().map(|p| buf[p].clone()).collect();
        let title = Rect::new(title.x - rect.x, title.y.saturating_sub(rect.y), title.width, title.height);
        l.kept = Some((rect, Kept { cells, width: rect.width, title, seed: l.seed }));
    }
}

#[cfg(test)]
mod tests {
    use super::super::Place;
    use super::*;
    use crate::theme;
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

    /// An exit that shows the kept splash, unchanged, for 300 ms.
    fn replay(k: Kept) -> Effect {
        fx::effect_fn_buf(k, (300, Interpolation::Linear), |k, ctx, buf| {
            for (i, c) in k.cells.iter().enumerate() {
                let p = (ctx.area.x + (i % k.width as usize) as u16, ctx.area.y + (i / k.width as usize) as u16);
                if ctx.timer.alpha() < 1.0 && buf[p].symbol() == " " {
                    buf[p] = c.clone();
                }
            }
        })
    }

    fn intro() -> Vec<(usize, Effect)> {
        vec![(TITLE, fx::fade_from_fg(super::super::WHITE, (200, Interpolation::Linear)))]
    }

    #[test]
    fn an_exit_plays_the_kept_splash_over_blank_cells_once_the_intro_ran() {
        let mut m = Motion::new(true);
        m.splash_intro(intro(), Some(replay), 7);
        let mut b = Buffer::empty(Rect::new(0, 0, 1, 1));
        frame(&mut m, &mut b, 20, true);
        assert!(m.leaving.as_ref().is_some_and(|l| l.kept.is_none()), "nothing kept mid-intro");
        for _ in 0..4 {
            frame(&mut m, &mut b, 100, true);
        }
        assert!(m.leaving.as_ref().is_some_and(|l| l.kept.as_ref().is_some_and(|k| k.1.title.y == 2)));
        frame(&mut m, &mut b, 16, false);
        assert_eq!(b[(4, 3)].symbol(), "L", "the logo plays on over the turn");
        assert_eq!(b[(0, 8)].symbol(), "›", "what replaced it is never painted over");
        for _ in 0..5 {
            frame(&mut m, &mut b, 100, false);
        }
        assert!(!m.running(), "the exit runs out");
        assert_eq!(b[(4, 3)].symbol(), " ");
    }

    #[test]
    fn a_block_mid_intro_drops_it_and_plays_no_exit() {
        let mut m = Motion::new(true);
        m.splash_intro(intro(), Some(replay), 7);
        let mut b = Buffer::empty(Rect::new(0, 0, 1, 1));
        frame(&mut m, &mut b, 20, true);
        frame(&mut m, &mut b, 16, false);
        assert!(m.fx.is_empty(), "nothing left to draw over the transcript");
        assert_eq!(b[(4, 3)].symbol(), " ");
    }

    #[test]
    fn off_queues_nothing() {
        let mut m = Motion::new(false);
        m.splash_intro(intro(), Some(replay), 7);
        assert!(!m.running() && m.leaving.is_none());
    }
}
