//! The splash's logos, one file each: its static art (what the splash draws,
//! and all `CONSTRUCT_MOTION=off` shows) and the intro that plays over it.
//! An intro may cut its logo away (`Cut`), and the splash then leaves the
//! title's rows blank. A launch picks one at random, so the splash rotates;
//! `CONSTRUCT_SPLASH=<name>` pins one. The design choice: a logo is data in
//! `LOGOS`, and motion only plays the effects it is handed, so adding a logo
//! is a new file and one line here. Art too wide for the terminal falls
//! back to `classic`, then to a one-line `◆ construct`. Under every logo,
//! the tagline's claim turns into what this home has learned (`turn`).

mod assembly;
mod classic;
mod cube;
mod cut;
mod follow;
mod font;
mod keystone;
mod pixels;
mod turn;

use crate::motion::Place;
use crate::theme;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use std::cell::Cell;
use std::rc::Rc;
use tachyonfx::Effect;

pub(crate) use turn::{settled, turn};

/// The tagline's claim: what the splash says until there is something
/// learned to show instead.
pub(crate) const CLAIM: &str = "lean · fast · learns as it goes";

/// A logo: its name (what `CONSTRUCT_SPLASH` takes), its art for a content
/// width (`None` when it does not fit), and its intro.
pub(crate) struct Logo {
    pub(crate) name: &'static str,
    pub(crate) art: fn(u16) -> Option<Art>,
    pub(crate) intro: fn(&Stage) -> Vec<(usize, Effect)>,
}

/// Every logo a launch may show. `classic` is first: the fallback.
pub(crate) const LOGOS: [Logo; 4] = [classic::LOGO, keystone::LOGO, assembly::LOGO, cube::LOGO];
const CLASSIC: usize = 0;

/// What a logo draws: rows of styled cells, their width, and any named
/// regions inside (`splash::EMBLEM` …) relative to its top left.
pub(crate) struct Art {
    pub(crate) rows: Vec<Line<'static>>,
    pub(crate) width: u16,
    pub(crate) subs: Vec<(usize, Rect)>,
}

/// Where the splash's parts landed (indexed by `splash::TITLE` …), the
/// launch's seed, and the splash's `Cut`, for intros that need any of them.
pub(crate) struct Stage<'a> {
    pub(crate) places: &'a [Place],
    pub(crate) seed: u64,
    pub(crate) cut: &'a Cut,
}

/// Whether an intro has cut the logo away. The effect that takes the title
/// sets it on its first frame, having copied the title to play on; the
/// splash reads it each frame and from then on draws the title's rows
/// blank, so the logo stays gone without an effect running forever. A flag
/// the effect sets, not a time, because motion's clock lags the wall clock
/// after a stall.
#[derive(Clone, Default)]
pub(crate) struct Cut(Rc<Cell<bool>>);

impl Cut {
    pub(crate) fn set(&self) {
        self.0.set(true);
    }

    pub(crate) fn is_set(&self) -> bool {
        self.0.get()
    }
}

impl Stage<'_> {
    pub(crate) fn get(&self, part: usize) -> Place {
        self.places.get(part).copied().unwrap_or_default()
    }

    /// Where the title sits inside part `within` (`SKY`, `HALO`), counted
    /// from that part's bottom edge: the rows above a title come and go as
    /// the splash re-centers (a session row arriving) or meets the top of
    /// the screen, but the rows under it stay put.
    pub(crate) fn title_in(&self, within: usize) -> Inset {
        let (t, a) = (self.get(crate::motion::splash::TITLE), self.get(within));
        Inset {
            left: t.left.saturating_sub(a.left),
            below: (a.start + a.len).saturating_sub(t.start + t.len) as u16,
            width: t.width,
            height: t.len as u16,
        }
    }
}

/// A title inside a larger part: its left column and the rows under it in
/// that part, and its size.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Inset {
    pub(crate) left: u16,
    pub(crate) below: u16,
    pub(crate) width: u16,
    pub(crate) height: u16,
}

impl Inset {
    /// The title's rect inside `a`, the part as placed this frame.
    pub(crate) fn rect(&self, a: Rect) -> Rect {
        let y = a.bottom().saturating_sub(self.below + self.height);
        Rect::new(a.x + self.left, y, self.width, self.height).intersection(a)
    }
}

/// This launch's logo: the one `CONSTRUCT_SPLASH` names, or one at random.
pub(crate) fn pick() -> usize {
    let pinned = std::env::var("CONSTRUCT_SPLASH").ok();
    pinned.and_then(|name| LOGOS.iter().position(|l| l.name == name.trim())).unwrap_or_else(|| {
        let nanos =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos() as usize);
        (nanos ^ std::process::id() as usize) % LOGOS.len()
    })
}

/// A seed for the intro's randomness (particles, flicker), from the clock.
pub(crate) fn seed() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64) | 1
}

/// The art to draw for `chosen` at `width`, and which logo it is: `chosen`
/// if it fits, else `classic` (whose intro also suits the one-line mark).
pub(crate) fn draw(chosen: usize, width: u16) -> (usize, Art) {
    let logo = LOGOS.get(chosen).unwrap_or(&LOGOS[CLASSIC]);
    match (logo.art)(width) {
        Some(art) => (chosen, art),
        None => (CLASSIC, (LOGOS[CLASSIC].art)(width).unwrap_or_else(narrow)),
    }
}

/// Whether `drawn` is `classic` (the splash shimmers it with motion off).
pub(crate) fn is_classic(drawn: usize) -> bool {
    drawn == CLASSIC
}

/// The one-line mark for a narrow terminal.
fn narrow() -> Art {
    let text = ["◆ construct".to_string()];
    Art { rows: gradient(&text, true), width: 11, subs: vec![] }
}

/// Rows of glyphs as lines in the wordmark gradient, blue to lavender.
pub(crate) fn gradient(rows: &[String], bold: bool) -> Vec<Line<'static>> {
    let n = rows.iter().map(|r| r.chars().count()).max().unwrap_or(1).max(1) as f32;
    let style = |i: usize| {
        let s = Style::new().fg(theme::lerp(theme::ACCENT, theme::ACCENT2, i as f32 / n));
        if bold { s.add_modifier(Modifier::BOLD) } else { s }
    };
    rows.iter()
        .map(|row| {
            Line::from(row.chars().enumerate().map(|(i, c)| Span::styled(c.to_string(), style(i))).collect::<Vec<_>>())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_every_logo_draws_wide_and_falls_back_narrow() {
        for (i, l) in LOGOS.iter().enumerate() {
            assert_eq!(LOGOS.iter().filter(|m| m.name == l.name).count(), 1, "{} is named once", l.name);
            let (drawn, art) = draw(i, 120);
            assert_eq!(drawn, i, "{} fits 120 columns", l.name);
            assert!(art.rows.iter().all(|r| r.width() <= art.width as usize), "{} rows fit its width", l.name);
            let (drawn, art) = draw(i, 30);
            assert!(is_classic(drawn) && art.width == 11, "{} falls back to the one-line mark", l.name);
        }
    }

    use crate::motion::splash::{EMBLEM, HALO, HINTS, MARK, PARTS, ROWS, RULE, SKY, TAGLINE, TITLE, WORD};
    use ratatui::buffer::Buffer;
    use tachyonfx::{Duration, EffectRenderer};

    /// A splash for `art` in 100×30, as `App::splash` lays one out (title at
    /// row 8 unless `stage_at` says otherwise, tagline 2 rows under it, then the rule, rows and hints), and
    /// where its parts landed.
    fn stage_for(art: &Art) -> (Buffer, Vec<Place>) {
        stage_at(art, 8)
    }

    /// The same splash with its title at row `top`.
    fn stage_at(art: &Art, top: u16) -> (Buffer, Vec<Place>) {
        let mut b = Buffer::empty(Rect::new(0, 0, 100, 30));
        let (left, h) = ((100 - art.width) / 2, art.rows.len());
        for (i, row) in art.rows.iter().enumerate() {
            b.set_line(left, top + i as u16, row, art.width);
        }
        let below = top as usize + h;
        let text = [
            (below + 1, "◆ lean · fast"),
            (below + 2, "──────────"),
            (below + 4, "model    x"),
            (below + 6, "enter send"),
        ];
        for (y, t) in text {
            b.set_string(30, y as u16, t, Style::new().fg(theme::SOFT));
        }
        let at = |start: usize, len: usize, left: u16, width: u16| Place { left, start, len, width };
        let mut p = vec![Place::default(); PARTS];
        p[TITLE] = at(top as usize, h, left, art.width);
        p[HALO] = at(top as usize - 3, h + 5, left - 14, art.width + 28);
        p[SKY] = at(0, top as usize + h + 1, left - 14, art.width + 28);
        p[TAGLINE] = at(below + 1, 1, 30, 13);
        p[MARK] = at(below + 1, 1, 30, 1);
        p[RULE] = at(below + 2, 1, 30, 10);
        p[ROWS] = at(below + 4, 1, 30, 10);
        p[HINTS] = at(below + 6, 1, 30, 10);
        for (part, r) in &art.subs {
            if [EMBLEM, WORD].contains(part) {
                p[*part] = at(top as usize + r.y as usize, r.height as usize, left + r.x, r.width);
            }
        }
        (b, p)
    }

    /// `still` with the title's rows blank, as the splash draws it once
    /// an intro has cut the logo away.
    fn without_title(still: &Buffer, places: &[Place]) -> Buffer {
        let mut b = still.clone();
        let t = places[TITLE];
        for y in t.start as u16..(t.start + t.len) as u16 {
            for x in 0..b.area.width {
                b[(x, y)] = ratatui::buffer::Cell::default();
            }
        }
        b
    }

    /// Play effects over a fresh frame every 16 ms, for `ms`, as the app
    /// draws it: `still`, or `still` without its title once `cut` is set.
    /// The last frame drawn.
    fn play(still: &Buffer, places: &[Place], fx: &mut [(usize, Effect)], cut: &Cut, ms: u32) -> Buffer {
        let mut b = still.clone();
        for _ in 0..ms / 16 {
            b = if cut.is_set() { without_title(still, places) } else { still.clone() };
            for (k, e) in fx.iter_mut() {
                let p = places[*k];
                let r = Rect::new(p.left, p.start as u16, p.width + 2, p.len as u16).intersection(b.area);
                if !r.is_empty() {
                    b.render_effect(e, r, Duration::from_millis(16));
                }
            }
        }
        b
    }

    #[test]
    fn every_intro_moves_then_settles_on_its_art_or_cuts_it_away() {
        for l in &LOGOS {
            let art = (l.art)(100).unwrap_or_else(narrow);
            let (still, places) = stage_for(&art);
            let cut = Cut::default();
            let mut fx = (l.intro)(&Stage { places: &places, seed: 42, cut: &cut });
            let early = play(&still, &places, &mut fx, &cut, 160);
            assert_ne!(early, still, "{}: something moves early on", l.name);
            let shaded = early.content.iter().any(|c| ["░", "▒", "▓"].contains(&c.symbol()));
            assert!(!shaded, "{}: no shaded blocks", l.name);
            let settled = play(&still, &places, &mut fx, &cut, 4000);
            assert!(fx.iter().all(|(_, e)| !e.running()), "{}: the intro runs out", l.name);
            assert_eq!(cut.is_set(), l.name == "keystone", "{}: only keystone cuts its logo away", l.name);
            let rest = if cut.is_set() { without_title(&still, &places) } else { still };
            assert_eq!(settled, rest, "{}: settles on its art, or on the splash without it", l.name);
        }
    }

    #[test]
    fn every_intro_says_when_its_tagline_is_in_so_the_turn_waits_for_it() {
        for l in &LOGOS {
            let (_, places) = stage_for(&(l.art)(100).unwrap_or_else(narrow));
            let ms = settled(&(l.intro)(&Stage { places: &places, seed: 1, cut: &Cut::default() }));
            assert!((500..3500).contains(&ms), "{}: tagline in at {ms} ms", l.name);
        }
    }

    #[test]
    fn the_drop_lands_where_the_splash_moved_to_mid_intro() {
        // A session row arriving re-centers the splash a row higher while
        // the logo is still falling; the drop must follow it.
        let k = &LOGOS[1];
        let art = (k.art)(100).unwrap_or_else(narrow);
        let (still, places) = stage_at(&art, 8);
        let (moved, moved_places) = stage_at(&art, 7);
        let cut = Cut::default();
        let mut fx = (k.intro)(&Stage { places: &places, seed: 5, cut: &cut });
        play(&still, &places, &mut fx, &cut, 304);
        let landed = play(&moved, &moved_places, &mut fx, &cut, 288); // down from the bounce, dust still out
        let row = |b: &Buffer, y: u16| (0..100).map(|x| b[(x, y)].symbol().to_string()).collect::<String>();
        assert_eq!(row(&landed, 7), row(&moved, 7), "the logo lands on its new rows, whole");
        assert!(
            row(&landed, 10).chars().any(|c| ('\u{2801}'..='\u{28ff}').contains(&c)),
            "dust under it: {:?}",
            row(&landed, 10)
        );
        let after = play(&moved, &moved_places, &mut fx, &cut, 4000);
        assert_eq!(after, without_title(&moved, &moved_places), "the cut follows it too");
    }

    #[test]
    fn keystone_lands_then_the_blade_cuts_it_and_the_halves_part_over_blank_cells_only() {
        let k = &LOGOS[1];
        let art = (k.art)(100).unwrap_or_else(narrow);
        let (still, places) = stage_for(&art);
        let cut = Cut::default();
        let mut fx = (k.intro)(&Stage { places: &places, seed: 3, cut: &cut });
        let t = places[TITLE];
        let rows = |b: &Buffer| -> Vec<String> {
            (0..30u16).map(|y| (0..100).map(|x| b[(x, y)].symbol().to_string()).collect()).collect()
        };
        let title_row = rows(&still)[t.start].clone();
        // what the splash drew around the logo keeps its glyphs: the blade
        // and the halves only take blank cells
        let kept = |b: &Buffer| {
            let ink = |x: u16, y: u16| !still[(x, y)].symbol().trim().is_empty();
            let title = |y: u16| (t.start..t.start + t.len).contains(&(y as usize));
            (0..30u16).all(|y| title(y) || (0..100).all(|x| !ink(x, y) || b[(x, y)] == still[(x, y)]))
        };

        let whole = play(&still, &places, &mut fx, &cut, 2000);
        assert!(!cut.is_set(), "the logo holds a beat before the blade");
        assert_eq!(rows(&whole)[t.start], title_row, "landed whole");

        let blade = play(&still, &places, &mut fx, &cut, 160);
        assert!(cut.is_set(), "the blade takes the logo");
        assert!(rows(&blade).iter().any(|r| r.contains('╱')), "the blade streaks through");
        assert!(kept(&blade), "the blade never draws over the rest of the splash");

        let apart = play(&still, &places, &mut fx, &cut, 400);
        assert_ne!(rows(&apart)[t.start], title_row, "the halves have parted");
        assert!(rows(&apart).iter().any(|r| r.contains(['▀', '▄', '█'])), "the halves are still going");
        assert!(kept(&apart), "the halves never draw over the rest of the splash");

        let gone = play(&still, &places, &mut fx, &cut, 1000);
        assert_eq!(gone, without_title(&still, &places), "nothing of it is left");
    }
}
