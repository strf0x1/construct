//! Modal overlays and peer views that sit above the transcript. Each overlay
//! owns its own state, key handling and rendering, and reports decisions back
//! to `app` through small action enums without depending on `app`.

use crate::text::wrap;
use crate::theme;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

pub(crate) mod ask;
pub(crate) mod diff;
pub(crate) mod files;
pub(crate) mod inspector;
pub(crate) mod peers;
pub(crate) mod picker;
pub(crate) mod prompt;
pub(crate) mod rail;
pub(crate) mod sessions;
pub(crate) mod setup;

/// A choice's full label as a filled bar, wrapped to `w` columns: the row
/// that says what answering it means. The permission panel and the peer popup
/// both draw their selection with it, so a long label is never cut (#515).
pub(crate) fn choice_bar(text: &str, color: Color, w: usize) -> Vec<Line<'static>> {
    let style = Style::new().fg(color).bg(theme::SELECTED_BG).add_modifier(Modifier::BOLD);
    let mark = Span::styled(" ❯ ", style);
    let hang = Span::styled("   ", Style::new().bg(theme::SELECTED_BG));
    let mut lines = wrap(vec![Span::styled(text.to_string(), style)], w, vec![mark], vec![hang]);
    for line in &mut lines {
        let used: usize = line.spans.iter().map(|s| s.content.width()).sum();
        let fill = w.saturating_sub(used);
        if fill > 0 {
            line.spans.push(Span::styled(" ".repeat(fill), Style::new().bg(theme::SELECTED_BG)));
        }
    }
    lines
}

/// What a key did to a list-picking modal (the model picker or session browser).
#[derive(Debug, PartialEq)]
pub(crate) enum Outcome {
    Stay,
    Close,
    /// User picked this id.
    Pick(String),
}
