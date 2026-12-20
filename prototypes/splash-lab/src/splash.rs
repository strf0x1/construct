//! The splash layout, as construct's `App::splash` lays it out (title, gap,
//! tagline, rule, gap, session rows, gap, hints, optically centered), plus
//! the bottom chrome (activity line, rule, composer, status bar) so a frame
//! here reads like a frame there.

use crate::theme::{self, ACCENT2, DIM, FAINT, SOFT};
use crate::variants::{TagFx, Title};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};
use tachyonfx::Effect;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Part {
    Title,
    /// The title and a margin around it, for effects that start off the logo.
    Halo,
    /// Everything above the title, down to the row under it: room to fall.
    Sky,
    /// Markers, not places: when an effect queued on one ends, the title
    /// (or the whole splash) stays gone until the next replay.
    ClearTitle,
    ClearAll,
    /// The emblem of a lockup.
    Emblem,
    /// The wordmark of a lockup.
    Word,
    /// The ◆ that opens the tagline.
    Mark,
    Tagline,
    Rule,
    Rows,
    Hints,
}

/// Where the parts landed, plus what an intro needs to know.
pub struct Placed {
    pub rects: Vec<(Part, Rect)>,
    pub tag: TagFx,
    pub seed: u64,
}

impl Placed {
    pub fn get(&self, p: Part) -> Rect {
        self.rects.iter().find(|(q, _)| *q == p).map_or(Rect::ZERO, |(_, r)| *r)
    }
}

/// The tagline's intro in the chosen treatment, starting after `delay`.
/// Where the title sits inside part `within`, for effects that move it.
pub fn offset(p: &Placed, within: Part) -> crate::cut::Off {
    let (t, a) = (p.get(Part::Title), p.get(within));
    (t.x - a.x, t.y - a.y, t.width, t.height)
}

pub fn tagline_fx(p: &Placed, delay: u32) -> Vec<(Part, Effect)> {
    use crate::fx::{beam_reveal, decode, glint, typewriter};
    use tachyonfx::fx::prolong_start;
    let body = match p.tag {
        TagFx::Beam => beam_reveal(550, ACCENT2),
        TagFx::Type => typewriter(1300),
        TagFx::Decode => decode(900, p.seed),
    };
    let glint_at = delay + if p.tag == TagFx::Beam { 120 } else { 40 };
    vec![(Part::Tagline, prolong_start(delay, body)), (Part::Mark, prolong_start(glint_at, glint(420)))]
}

const HINTS_KEYS: [(&str, &str); 6] = [
    ("enter", "send"),
    ("alt+enter", "newline"),
    ("esc", "interrupt"),
    ("ctrl+o", "tools"),
    ("pgup/pgdn", "scroll"),
    ("/help", "commands"),
];

const INFO: [(&str, &str); 3] = [
    ("model", "anthropic/claude-sonnet-5.5"),
    ("endpoint", "https://openrouter.ai/api/v1"),
    ("session", "20261215-045602-5720"),
];

/// Draw the splash into `area` and say where its parts went.
pub fn draw(buf: &mut Buffer, area: Rect, title: &Title, tagline: &str) -> Vec<(Part, Rect)> {
    let w = area.width as usize;
    let title_w = title.width as usize;
    let info_w = INFO.iter().map(|(_, v)| 9 + v.width()).max().unwrap_or(0).max(title_w);
    let col_pad = |block_w: usize| if w > block_w + 4 { (w - block_w) / 2 } else { 2 };
    let logo_pad = col_pad(title_w);
    let info_pad = col_pad(info_w.min(w.saturating_sub(4)));
    let content_h = title.rows.len() + 1 + 1 + 1 + 1 + INFO.len() + 1 + 1;
    let top = (area.height as usize).saturating_sub(content_h) * 2 / 5;

    let mut lines: Vec<Line<'static>> = vec![Line::default(); top];
    let mut parts = Vec::new();
    let mut place = |p: Part, x: usize, y: usize, w: usize, h: usize| {
        parts.push((p, Rect::new(area.x + x as u16, area.y + y as u16, w as u16, h as u16)));
    };

    let title_y = lines.len();
    place(Part::Title, logo_pad, title_y, title_w, title.rows.len());
    for (p, r) in &title.subs {
        place(*p, logo_pad + r.x as usize, title_y + r.y as usize, r.width as usize, r.height as usize);
    }
    let halo_x = logo_pad.saturating_sub(14);
    let halo_y = title_y.saturating_sub(3);
    let halo_w = (title_w + 28).min(w.saturating_sub(halo_x));
    place(Part::Halo, halo_x, halo_y, halo_w, title.rows.len() + 5);
    let sky_y = title_y.min(2);
    place(Part::Sky, halo_x, sky_y, halo_w, title_y + title.rows.len() + 1 - sky_y);
    for row in &title.rows {
        let mut t = vec![Span::raw(" ".repeat(logo_pad))];
        t.extend(row.spans.iter().cloned());
        lines.push(Line::from(t));
    }
    lines.push(Line::default());

    let tag_text = format!("◆ {tagline}");
    let tag_pad = col_pad(tag_text.width());
    place(Part::Mark, tag_pad, lines.len(), 1, 1);
    place(Part::Tagline, tag_pad, lines.len(), tag_text.width() + 2, 1);
    lines.push(Line::from(vec![
        Span::raw(" ".repeat(tag_pad)),
        Span::styled("◆ ", Style::new().fg(ACCENT2)),
        Span::styled(tagline.to_string(), Style::new().fg(SOFT)),
    ]));

    let rule_w = title_w.min(w.saturating_sub(4));
    let rule_pad = col_pad(rule_w);
    place(Part::Rule, rule_pad, lines.len(), rule_w, 1);
    lines.push(Line::from(vec![Span::raw(" ".repeat(rule_pad)), Span::styled("─".repeat(rule_w), theme::faint())]));
    lines.push(Line::default());

    place(Part::Rows, info_pad, lines.len(), info_w + 2, INFO.len());
    for (k, v) in INFO {
        lines.push(Line::from(vec![
            Span::raw(" ".repeat(info_pad)),
            Span::styled(format!("{k:<9}"), theme::faint()),
            Span::styled(v, theme::dim()),
        ]));
    }
    lines.push(Line::default());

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
    place(Part::Hints, hints_pad, lines.len(), hints_w + 2, 1);
    let mut hints = vec![Span::raw(" ".repeat(hints_pad))];
    hints.extend(hints_inner);
    lines.push(Line::from(hints));

    Paragraph::new(lines).render(area, buf);
    parts.into_iter().map(|(p, r)| (p, r.intersection(area))).collect()
}

/// The activity line, rule, composer and status bar under the transcript.
pub fn chrome(buf: &mut Buffer, area: Rect) {
    let y = area.bottom().saturating_sub(3);
    let w = area.width as usize;
    buf.set_string(area.x, y, "─".repeat(w), Style::new().fg(FAINT));
    buf.set_string(area.x, y + 1, "› ", Style::new().fg(ACCENT2).add_modifier(Modifier::BOLD));
    buf.set_string(area.x + 2, y + 1, "ask construct anything… (/help)", Style::new().fg(FAINT));
    buf.set_string(area.x, y + 2, " ◆ ", Style::new().fg(ACCENT2));
    buf.set_string(area.x + 3, y + 2, INFO[0].1, Style::new().fg(DIM));
    let right: [(&str, Style); 7] = [
        ("billed ↑", theme::faint()),
        ("0", Style::new().fg(SOFT)),
        (" ↓", theme::faint()),
        ("0", Style::new().fg(SOFT)),
        (" · cache ", theme::faint()),
        ("0%", Style::new().fg(SOFT)),
        (" · 045602-5720", theme::faint()),
    ];
    let rw: usize = right.iter().map(|(s, _)| s.width()).sum();
    let mut x = area.right().saturating_sub(rw as u16);
    for (s, st) in right {
        buf.set_string(x, y + 2, s, st);
        x += s.width() as u16;
    }
}
