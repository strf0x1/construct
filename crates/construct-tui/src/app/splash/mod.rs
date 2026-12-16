//! The splash: what an empty transcript shows — this launch's logo (one of
//! `crate::logo`'s, picked at startup so the splash rotates, or the one-line
//! mark on a narrow terminal) centered optically in the viewport over a
//! subtle divider rule, the session's model and endpoint underneath, and key
//! hints. It records where its parts landed for `motion::splash`, and on its
//! first frame hands motion the drawn logo's intro; with motion off the
//! static art shows at once (classic still shimmers in). Once an intro cuts
//! its logo away (`logo::Cut`) the title's rows stay, blank. The
//! tagline claims "learns as it goes" until `learned` has counted something
//! learned, then shows that instead, turning into it once the claim is in.

mod learned;

use super::App;
use crate::logo::{self, CLAIM, Cut, LOGOS, Stage};
use crate::motion::Place;
use crate::motion::splash::{EMBLEM, HALO, HINTS, MARK, PARTS, ROWS, RULE, SKY, TAGLINE, TITLE, WORD};
use crate::theme;
use construct_core::config::{Paths, SandboxFallback};
use learned::Learned;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Instant;
use unicode_width::UnicodeWidthStr;

/// The key hints under the splash: key, then what it does.
const HINTS_KEYS: [(&str, &str); 6] = [
    ("enter", "send"),
    ("alt+enter", "newline"),
    ("esc", "interrupt"),
    ("ctrl+o", "tools"),
    ("pgup/pgdn", "scroll"),
    ("/help", "commands"),
];

/// Margin around the title that `HALO` adds, across and above.
const HALO_X: usize = 14;
const HALO_Y: usize = 3;

/// How long the claim holds, once in, before it turns into what was learned.
const HOLD_MS: u32 = 650;

/// The splash's logo for this launch, the seed its motion uses, which
/// logo's art was drawn (and its intro queued for), once one was, whether
/// that intro has cut it away, and what the tagline needs: what was learned
/// (once counted), when the intro began and when its tagline was in, and
/// whether the turn has been queued.
pub(super) struct Splash {
    logo: usize,
    seed: u64,
    drawn: Option<usize>,
    cut: Cut,
    learned: Option<Learned>,
    counting: Option<Receiver<Learned>>,
    intro: Option<(Instant, u32)>,
    turned: bool,
}

impl Splash {
    pub(super) fn pick() -> Self {
        let (logo, seed) = (logo::pick(), logo::seed());
        Self { logo, seed, drawn: None, cut: Cut::default(), learned: None, counting: None, intro: None, turned: false }
    }

    /// What was learned, once counted; polled each splash frame.
    fn learned(&mut self) -> Option<&Learned> {
        match self.counting.as_ref().map(Receiver::try_recv) {
            Some(Ok(l)) => (self.learned, self.counting) = (Some(l), None),
            Some(Err(TryRecvError::Disconnected)) => self.counting = None,
            _ => {}
        }
        self.learned.as_ref()
    }
}

/// The splash's sandbox row on a machine that can't sandbox commands.
fn sandbox_row(f: SandboxFallback) -> &'static str {
    match f {
        SandboxFallback::Off => "off: this computer can't sandbox commands",
        SandboxFallback::Ask => "none here: asks before the first command",
        SandboxFallback::Refuse => "none here: shell commands won't run",
    }
}

impl App {
    /// Count what this home has learned, off the UI path: called once the
    /// first frame is up.
    pub(crate) fn count_learned(&mut self, paths: Paths) {
        self.splash.counting = Some(Learned::start(paths, self.cfg.memory.clone()));
    }

    pub(super) fn splash(&mut self, width: u16, height: u16, phase: f32) -> (Vec<Line<'static>>, Vec<Place>) {
        let w = width as usize;
        let (drawn, art) = logo::draw(self.splash.logo, width);
        let title_w = art.width as usize;

        // Session info rows: align their block cleanly beneath the logo.
        let mut info = vec![("model", self.cfg.model.clone()), ("endpoint", self.cfg.endpoint().base_url)];
        if !self.session.is_empty() {
            info.push(("session", self.session.clone()));
        }
        // A machine that can't sandbox commands says so before anything runs (ADR 0087).
        let fallback = self.cfg.sandbox.fallback_in_force();
        if let Some(f) = fallback {
            info.push(("sandbox", sandbox_row(f).into()));
        }
        let rows_w = info.iter().map(|(_, v)| 9 + v.width()).max().unwrap_or(0);
        let info_w = rows_w.max(title_w);
        let col_pad = |block_w: usize| {
            if w > block_w + 4 { (w - block_w) / 2 } else { 2 }
        };
        let logo_pad = col_pad(title_w);
        let info_pad = col_pad(info_w.min(w.saturating_sub(4)));

        // Content height: title + gap + tagline + rule + gap + info + gap + hints.
        let content_h = art.rows.len() + 1 + 1 + 1 + 1 + info.len() + 1 + 1;
        // Optical vertical center (slightly above geometric midpoint).
        let top = (height as usize).saturating_sub(content_h) * 2 / 5;
        let mut lines = vec![Line::default(); top];
        let mut places = vec![Place::default(); PARTS];
        let at = |start: usize, len: usize, left: usize, width: usize| Place {
            left: left as u16,
            start,
            len,
            width: width as u16,
        };

        // 1. The logo, and the room around it its motion may use
        let title_y = lines.len();
        places[TITLE] = at(title_y, art.rows.len(), logo_pad, title_w);
        let (halo_left, halo_y) = (logo_pad.saturating_sub(HALO_X), title_y.saturating_sub(HALO_Y));
        let halo_w = (title_w + 2 * HALO_X).min(w.saturating_sub(halo_left));
        places[HALO] = at(halo_y, title_y + art.rows.len() + 2 - halo_y, halo_left, halo_w);
        places[SKY] = at(0, title_y + art.rows.len() + 1, halo_left, halo_w);
        for (part, r) in &art.subs {
            if let Some(p) = places.get_mut(*part).filter(|_| [EMBLEM, WORD].contains(part)) {
                *p = at(title_y + r.y as usize, r.height as usize, logo_pad + r.x as usize, r.width as usize);
            }
        }
        let shimmer = logo::is_classic(drawn) && phase < 1.6 && !self.motion.on();
        let gone = self.splash.drawn == Some(drawn) && self.splash.cut.is_set();
        for row in art.rows {
            if gone {
                lines.push(Line::default());
                continue;
            }
            let mut t = vec![Span::raw(" ".repeat(logo_pad))];
            if shimmer {
                let text: String = row.spans.iter().map(|s| s.content.as_ref()).collect();
                t.extend(theme::shimmer(&text, phase, theme::ACCENT, Color::Rgb(235, 235, 255)));
            } else {
                t.extend(row.spans);
            }
            lines.push(Line::from(t));
        }
        lines.push(Line::default());

        // 2. Tagline: the claim, or what was learned. Its rect spans both
        // lines, and the ◆ the intro glints is the claim's, shown first.
        let learned = self.splash.learned().and_then(|l| l.line(w.saturating_sub(4)));
        let turns = learned.is_some();
        let words = learned.unwrap_or_else(|| vec![Span::styled(CLAIM, Style::new().fg(theme::SOFT))]);
        let (tag_w, claim_w) = (2 + words.iter().map(|s| s.content.width()).sum::<usize>(), 2 + CLAIM.width());
        let (tag_pad, claim_pad) = (col_pad(tag_w), col_pad(claim_w));
        let tag_left = tag_pad.min(claim_pad);
        places[TAGLINE] = at(lines.len(), 1, tag_left, (tag_pad + tag_w).max(claim_pad + claim_w) - tag_left);
        places[MARK] = at(lines.len(), 1, claim_pad, 1);
        let mut tag = vec![Span::raw(" ".repeat(tag_pad)), Span::styled("◆ ", Style::new().fg(theme::ACCENT2))];
        tag.extend(words);
        lines.push(Line::from(tag));

        // 3. Subtle divider rule matching the wordmark width
        let rule_w = title_w.min(w.saturating_sub(4));
        let rule_pad = col_pad(rule_w);
        places[RULE] = at(lines.len(), 1, rule_pad, rule_w);
        lines.push(Line::from(vec![Span::raw(" ".repeat(rule_pad)), Span::styled("─".repeat(rule_w), theme::faint())]));
        lines.push(Line::default());

        // 4. Session info rows
        places[ROWS] = at(lines.len(), info.len(), info_pad, rows_w);
        for (k, v) in info {
            let style = match (k, fallback) {
                ("sandbox", Some(SandboxFallback::Off)) => Style::new().fg(theme::RED),
                ("sandbox", _) => Style::new().fg(theme::YELLOW),
                _ => theme::dim(),
            };
            lines.push(Line::from(vec![
                Span::raw(" ".repeat(info_pad)),
                Span::styled(format!("{k:<9}"), theme::faint()),
                Span::styled(v, style),
            ]));
        }
        lines.push(Line::default());

        // 5. Key hints
        let mut hints_inner = Vec::new();
        for (i, (key, what)) in HINTS_KEYS.iter().enumerate() {
            if i > 0 {
                hints_inner.push(Span::styled(" · ", theme::faint()));
            }
            hints_inner.push(Span::styled(*key, theme::accent()));
            hints_inner.push(Span::styled(format!(" {what}"), theme::faint()));
        }
        let hints_w: usize = hints_inner.iter().map(|s| s.content.width()).sum();
        let hints_pad = col_pad(hints_w);
        places[HINTS] = at(lines.len(), 1, hints_pad, hints_w);
        let mut hints = vec![Span::raw(" ".repeat(hints_pad))];
        hints.extend(hints_inner);
        lines.push(Line::from(hints));

        self.splash_motion(drawn, &places);
        if turns {
            self.splash_turn(claim_pad - tag_left);
        }
        (lines, places)
    }

    /// Once, when what was learned is first drawn: turn the claim into it,
    /// as soon as the intro's tagline has been in for `HOLD_MS`.
    fn splash_turn(&mut self, claim_x: usize) {
        if std::mem::replace(&mut self.splash.turned, true) || !self.motion.on() {
            return;
        }
        let since = |(at, ms): (Instant, u32)| (ms + HOLD_MS).saturating_sub(at.elapsed().as_millis() as u32);
        let wait = self.splash.intro.map_or(0, since);
        self.motion.splash_turn(logo::turn(claim_x as u16, wait, self.splash.seed));
    }

    /// The first splash frame queues the drawn logo's intro. If later
    /// frames draw another logo (the terminal shrank under a wide one), its
    /// effects no longer fit what is drawn: drop them, and show whichever
    /// logo is drawn now even if the intro had cut its own away.
    fn splash_motion(&mut self, drawn: usize, places: &[Place]) {
        match self.splash.drawn {
            Some(d) if d == drawn => {}
            Some(_) => {
                self.motion.splash_drop();
                self.splash.cut = Cut::default();
            }
            None if self.motion.on() => {
                if let Some(l) = LOGOS.get(drawn) {
                    let fx = (l.intro)(&Stage { places, seed: self.splash.seed, cut: &self.splash.cut });
                    self.splash.intro = Some((Instant::now(), logo::settled(&fx)));
                    self.motion.splash_intro(fx);
                }
            }
            None => {}
        }
        self.splash.drawn = Some(drawn);
    }
}
