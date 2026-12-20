//! The logos under trial. Each draws a static title (what motion-off shows,
//! and what every effect starts from) and queues its intro, in one or more
//! takes (alternative motions for the same letterforms).

pub mod assembly;
pub mod cube;
pub mod current;
pub mod keystone;

use crate::splash::{Part, Placed};
use ratatui::layout::Rect;
use ratatui::text::Line;
use tachyonfx::Effect;

pub struct Title {
    pub rows: Vec<Line<'static>>,
    pub width: u16,
    /// Named regions inside the title, relative to its top-left.
    pub subs: Vec<(Part, Rect)>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum TagFx {
    Beam,
    Type,
    Decode,
}

impl TagFx {
    pub fn label(self) -> &'static str {
        match self {
            TagFx::Beam => "beam",
            TagFx::Type => "type",
            TagFx::Decode => "decode",
        }
    }
    pub fn next(self) -> Self {
        match self {
            TagFx::Beam => TagFx::Type,
            TagFx::Type => TagFx::Decode,
            TagFx::Decode => TagFx::Beam,
        }
    }
}

pub struct Variant {
    pub name: &'static str,
    pub takes: &'static [&'static str],
    /// The tagline treatment that suits it.
    pub tag: TagFx,
    /// The static title for a content width.
    pub title: fn(u16) -> Title,
    /// The intro for a take, over the parts as placed.
    pub intro: fn(usize, &Placed) -> Vec<(Part, Effect)>,
}

pub const ALL: &[Variant] = &[current::VARIANT, keystone::VARIANT, assembly::VARIANT, cube::VARIANT];

/// The one-line fallback every variant uses on a narrow terminal.
pub fn narrow() -> Title {
    use crate::theme::{ACCENT, ACCENT2};
    use ratatui::style::{Modifier, Style};
    use ratatui::text::Span;
    let spans: Vec<Span<'static>> = "◆ construct"
        .chars()
        .enumerate()
        .map(|(i, c)| {
            let fg = crate::theme::lerp(ACCENT, ACCENT2, i as f32 / 11.0);
            Span::styled(c.to_string(), Style::new().fg(fg).add_modifier(Modifier::BOLD))
        })
        .collect();
    Title { rows: vec![Line::from(spans)], width: 11, subs: vec![] }
}

/// Rows of glyph strings as gradient lines, blue to lavender left to right.
pub fn gradient_rows(rows: &[String], bold: bool) -> Vec<Line<'static>> {
    use ratatui::style::{Modifier, Style};
    use ratatui::text::Span;
    let n = rows.iter().map(|r| r.chars().count()).max().unwrap_or(1).max(1) as f32;
    rows.iter()
        .map(|row| {
            Line::from(
                row.chars()
                    .enumerate()
                    .map(|(i, c)| {
                        let mut s = Style::new().fg(crate::theme::grad(i as f32 / n));
                        if bold {
                            s = s.add_modifier(Modifier::BOLD);
                        }
                        Span::styled(c.to_string(), s)
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .collect()
}
