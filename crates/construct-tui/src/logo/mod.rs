//! The splash's logos, one file each: its static art (what the splash draws,
//! and all `CONSTRUCT_MOTION=off` shows) and the intro that plays over it,
//! plus, for a logo that has one, the exit played as the first turn replaces
//! the splash. A launch picks one at random, so the splash rotates;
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
use crate::motion::splash::Exit;
use crate::theme;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use tachyonfx::Effect;

pub(crate) use turn::{settled, turn};

/// The tagline's claim: what the splash says until there is something
/// learned to show instead.
pub(crate) const CLAIM: &str = "lean · fast · learns as it goes";

/// A logo: its name (what `CONSTRUCT_SPLASH` takes), its art for a content
/// width (`None` when it does not fit), its intro, and its exit if any.
pub(crate) struct Logo {
    pub(crate) name: &'static str,
    pub(crate) art: fn(u16) -> Option<Art>,
    pub(crate) intro: fn(&Stage) -> Vec<(usize, Effect)>,
    pub(crate) exit: Option<Exit>,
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

/// Where the splash's parts landed (indexed by `splash::TITLE` …), and the
/// launch's seed, for intros that need either.
pub(crate) struct Stage<'a> {
    pub(crate) places: &'a [Place],
    pub(crate) seed: u64,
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

    use crate::motion::splash::{EMBLEM, HALO, HINTS, Kept, MARK, PARTS, ROWS, RULE, SKY, TAGLINE, TITLE, WORD};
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

    /// Play effects over a fresh copy of `still` every frame, 16 ms apart,
    /// for `ms`; the last frame drawn.
    fn play(still: &Buffer, places: &[Place], fx: &mut [(usize, Effect)], ms: u32) -> Buffer {
        let mut b = still.clone();
        for _ in 0..ms / 16 {
            b = still.clone();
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
    fn every_intro_moves_then_settles_on_its_art() {
        for l in &LOGOS {
            let art = (l.art)(100).unwrap_or_else(narrow);
            let (still, places) = stage_for(&art);
            let stage = Stage { places: &places, seed: 42 };
            let mut fx = (l.intro)(&stage);
            let early = play(&still, &places, &mut fx, 160);
            assert_ne!(early, still, "{}: something moves early on", l.name);
            let shaded = early.content.iter().any(|c| ["░", "▒", "▓"].contains(&c.symbol()));
            assert!(!shaded, "{}: no shaded blocks", l.name);
            let settled = play(&still, &places, &mut fx, 4000);
            assert!(fx.iter().all(|(_, e)| !e.running()), "{}: the intro runs out", l.name);
            assert_eq!(settled, still, "{}: settles on its art", l.name);
        }
    }

    #[test]
    fn every_intro_says_when_its_tagline_is_in_so_the_turn_waits_for_it() {
        for l in &LOGOS {
            let (_, places) = stage_for(&(l.art)(100).unwrap_or_else(narrow));
            let ms = settled(&(l.intro)(&Stage { places: &places, seed: 1 }));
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
        let mut fx = (k.intro)(&Stage { places: &places, seed: 5 });
        play(&still, &places, &mut fx, 304);
        let landed = play(&moved, &moved_places, &mut fx, 288); // down from the bounce, dust still out
        let row = |b: &Buffer, y: u16| (0..100).map(|x| b[(x, y)].symbol().to_string()).collect::<String>();
        assert_eq!(row(&landed, 7), row(&moved, 7), "the logo lands on its new rows, whole");
        assert!(
            row(&landed, 10).chars().any(|c| ('\u{2801}'..='\u{28ff}').contains(&c)),
            "dust under it: {:?}",
            row(&landed, 10)
        );
        assert_eq!(play(&moved, &moved_places, &mut fx, 4000), moved, "it settles on the moved splash");
    }

    #[test]
    fn keystone_leaves_by_the_blade_over_blank_cells_only() {
        let k = &LOGOS[1];
        let exit = k.exit.unwrap_or_else(|| panic!("keystone has an exit"));
        let art = (k.art)(100).unwrap_or_else(narrow);
        let (still, places) = stage_for(&art);
        let t = places[TITLE];
        let kept: Vec<_> = still.content.clone();
        let title = Rect::new(t.left, t.start as u16, t.width, t.len as u16);
        let mut fx = [(0usize, exit(Kept { cells: kept, width: 100, title, seed: 3 }))];
        let mut over = Buffer::empty(still.area);
        over.set_string(0, 28, "› hi", Style::new());
        let whole = [Place { left: 0, start: 0, len: 30, width: 98 }];
        let cut = play(&over, &whole, &mut fx, 96);
        assert!((0..30).any(|y| (0..100).any(|x| cut[(x, y)].symbol() == "╱")), "the blade streaks through");
        let apart = play(&over, &whole, &mut fx, 400);
        assert_eq!(apart[(0, 28)].symbol(), "›", "what replaced the splash shows through");
        assert_ne!(apart, over, "the halves are still going");
        let gone = play(&over, &whole, &mut fx, 700);
        assert_eq!(gone, over, "nothing is left");
    }
}
