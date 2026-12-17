//! The peer popup's masked sudo renderer: same bounded, scrollable,
//! anti-spoofing layout as the local panel, badged with the peer id so it
//! cannot be mistaken for a command on this host.

use super::{BADGE_FG, lay_out_with, sanitize_text};
use crate::theme;
use construct_core::permission::SudoAsk;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph};
use std::cell::Cell;

/// Draw the peer's sudo prompt centered in `area`; returns the popup rect.
#[expect(clippy::too_many_arguments, reason = "peer popup renderer mirroring the local sudo panel")]
pub(crate) fn render(
    f: &mut Frame,
    area: Rect,
    peer: &str,
    s: &SudoAsk,
    secret_len: usize,
    scroll: usize,
    scroll_limit: &Cell<usize>,
    phase: f32,
    ready: bool,
) -> Rect {
    let width = area.width.saturating_sub(4).min(84);
    let inner_w = width.saturating_sub(4) as usize;
    let cap = if area.height >= 14 { (area.height * 2 / 3).max(14).min(area.height) } else { area.height };
    let clean_peer = sanitize_text(peer);
    let intro = format!("{clean_peer} asks to authenticate sudo on its own machine (-k; password is never stored):");
    let lines = lay_out_with(s, secret_len, scroll, scroll_limit, inner_w, cap.saturating_sub(2) as usize, &intro);
    let height = (lines.len() as u16 + 2).min(area.height);
    let at = Rect::new(area.x + (area.width - width) / 2, area.y + (area.height - height) / 2, width, height);
    let edge = theme::pulse(phase, theme::ORANGE, theme::YELLOW);
    let badge = Span::styled(
        format!(" ⇄ SUDO · {clean_peer} "),
        Style::new().fg(BADGE_FG).bg(edge).add_modifier(Modifier::BOLD),
    );
    let hint = if ready { " ↑↓ scroll · enter confirm · esc deny " } else { " … " };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(edge))
        .padding(Padding::horizontal(1))
        .title_top(Line::from(vec![badge, Span::raw(" ")]))
        .title_bottom(Line::from(Span::styled(hint, theme::dim())));
    let inner = block.inner(at);
    f.render_widget(Clear, at);
    f.render_widget(block, at);
    f.render_widget(Paragraph::new(lines), inner);
    at
}
