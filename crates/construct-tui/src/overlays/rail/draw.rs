//! Pure rail formatting: section lines, truncation and countdowns.

use crate::overlays::peers::TileRow;
use crate::text::fit;
use crate::theme;
use construct_core::tools::{McpSnapshot, McpStatus};
use construct_core::wake::WakeSnapshot;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

pub(crate) struct Plan {
    pub(crate) area: Rect,
    pub(crate) lines: Vec<Line<'static>>,
    /// Visible peer rows only, for the peer tile motion.
    pub(crate) tile: Option<(Rect, Vec<TileRow>)>,
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

pub(crate) fn plan(
    hub_line: Option<&Line<'static>>,
    peer_lines: &[Line<'static>],
    peer_rows: &[TileRow],
    mcp: &[McpSnapshot],
    wakes: &[WakeSnapshot],
    now: u64,
    area: Rect,
) -> Plan {
    let width = area.width as usize;
    let max_h = area.height as usize;
    let mut sections: Vec<(&'static str, Vec<Line<'static>>)> = Vec::new();
    if let Some(line) = hub_line {
        sections.push(("hub", vec![line.clone()]));
    }
    if !peer_lines.is_empty() {
        sections.push(("peers", peer_lines.to_vec()));
    }
    let mcp_lines: Vec<Line<'static>> = mcp.iter().map(|m| mcp_line(m, width)).collect();
    if !mcp_lines.is_empty() {
        sections.push(("mcp", mcp_lines));
    }
    let wake_lines: Vec<Line<'static>> =
        wakes.iter().filter(|w| !w.id.is_empty()).map(|w| wake_line(w, now, width)).collect();
    if !wake_lines.is_empty() {
        sections.push(("wakes", wake_lines));
    }
    if sections.is_empty() {
        return Plan { area, lines: Vec::new(), tile: None };
    }

    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut tile = None;
    for (title, rows) in sections {
        // Need room for a blank separator (unless first), the header and one row.
        let sep = usize::from(!lines.is_empty());
        let extra = sep + 1 + 1;
        if lines.len() + extra > max_h {
            break;
        }
        if sep == 1 {
            lines.push(Line::default());
        }
        lines.push(Line::from(Span::styled(title, theme::faint())));
        let row_y = lines.len() as u16;
        let mut visible = 0usize;
        for row in rows {
            if lines.len() >= max_h {
                break;
            }
            if title == "peers" && visible < peer_rows.len() {
                visible += 1;
            }
            lines.push(row);
        }
        if title == "peers" && visible > 0 {
            let visible_rows = peer_rows[..visible].to_vec();
            tile = Some((Rect::new(area.x, area.y + row_y, area.width, visible as u16), visible_rows));
        }
    }
    Plan { area, lines, tile }
}

fn mcp_line(m: &McpSnapshot, width: usize) -> Line<'static> {
    let (mark, color, suffix) = match &m.status {
        McpStatus::Idle => ("○", theme::DIM, String::new()),
        McpStatus::Starting => ("◌", theme::YELLOW, String::new()),
        McpStatus::Connected { tools } => ("●", theme::GREEN, format!(" {tools}t")),
        McpStatus::Failed { .. } => ("✗", theme::RED, " error".into()),
    };
    let room = width.saturating_sub(3 + suffix.width());
    let name = fit(&m.name, room);
    let mut spans = vec![
        Span::styled(format!(" {mark} "), Style::new().fg(color)),
        Span::styled(name, Style::new().add_modifier(Modifier::BOLD)),
    ];
    if !suffix.is_empty() {
        let sc = if matches!(m.status, McpStatus::Failed { .. }) { theme::RED } else { theme::DIM };
        spans.push(Span::styled(suffix, Style::new().fg(sc)));
    }
    Line::from(spans)
}

fn wake_line(w: &WakeSnapshot, now: u64, width: usize) -> Line<'static> {
    let failed = w.error.is_some();
    let (mark, color, suffix, label_style) = if failed {
        ("✗", theme::RED, " error".to_string(), Style::new().add_modifier(Modifier::BOLD))
    } else if w.paused {
        ("⏸", theme::YELLOW, " paused".to_string(), Style::new().fg(theme::DIM))
    } else {
        let mut s = format!(" ×{}", w.run_count);
        if let Some(next) = w.next_fire_at {
            s.push_str(&format!(" · {}", countdown(next, now)));
        }
        ("↻", theme::ACCENT, s, Style::new().add_modifier(Modifier::BOLD))
    };
    let room = width.saturating_sub(3 + suffix.width());
    let label = fit(&w.label, room);
    let suffix_color = if failed {
        theme::RED
    } else if w.paused {
        theme::YELLOW
    } else {
        theme::DIM
    };
    Line::from(vec![
        Span::styled(format!(" {mark} "), Style::new().fg(color)),
        Span::styled(label, label_style),
        Span::styled(suffix, Style::new().fg(suffix_color)),
    ])
}

/// `2m`, `12s`, `1h`, `now`: compact remaining time to `next` (epoch ms).
pub(crate) fn countdown(next: u64, now: u64) -> String {
    if next <= now {
        return "now".into();
    }
    let secs = (next - now) / 1000;
    if secs < 1 {
        "1s".into()
    } else if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86_400)
    }
}

#[cfg(test)]
mod tests {
    use super::super::WIDTH;
    use super::*;

    fn text(l: &Line) -> String {
        l.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn countdowns_are_short_and_round_up() {
        assert_eq!(countdown(1_000, 1_000), "now");
        assert_eq!(countdown(1_900, 1_000), "1s");
        assert_eq!(countdown(13_000, 1_000), "12s");
        assert_eq!(countdown(121_000, 1_000), "2m");
        assert_eq!(countdown(3_601_000, 1_000), "1h");
        assert_eq!(countdown(172_801_000, 1_000), "2d");
    }

    #[test]
    fn mcp_rows_show_state_tool_count_and_failure() {
        let rows = [
            McpSnapshot { name: "github".into(), status: McpStatus::Connected { tools: 12 } },
            McpSnapshot { name: "linear".into(), status: McpStatus::Idle },
            McpSnapshot { name: "fs".into(), status: McpStatus::Failed { error: "boom".into() } },
        ];
        assert_eq!(text(&mcp_line(&rows[0], 30)), " ● github 12t");
        assert_eq!(text(&mcp_line(&rows[1], 30)), " ○ linear");
        assert_eq!(text(&mcp_line(&rows[2], 30)), " ✗ fs error");
        assert_eq!(mcp_line(&rows[0], 30).spans[0].style.fg, Some(theme::GREEN));
        assert_eq!(mcp_line(&rows[2], 30).spans[0].style.fg, Some(theme::RED));
    }

    #[test]
    fn wake_rows_show_count_countdown_and_pause() {
        let at = 10_000;
        let w = |id: &str, label: &str, count, next, paused| WakeSnapshot {
            id: id.into(),
            label: label.into(),
            run_count: count,
            next_fire_at: next,
            paused,
            error: None,
        };
        assert_eq!(
            text(&wake_line(&w("lint", "lint-watch", 4, Some(at + 121_000), false), at, 30)),
            " ↻ lint-watch ×4 · 2m"
        );
        assert_eq!(text(&wake_line(&w("w1", "file watched.txt", 0, None, true), at, 30)), " ⏸ file watched.txt paused");
        let mut broken = w("gate", "gate", 0, None, false);
        broken.error = Some("bad syntax".into());
        let line = wake_line(&broken, at, 30);
        assert_eq!(text(&line), " ✗ gate error");
        assert_eq!(line.spans[0].style.fg, Some(theme::RED));
        assert_eq!(line.spans[2].style.fg, Some(theme::RED));
    }

    #[test]
    fn empty_sections_are_omitted_and_sections_clip_to_height() {
        let area = Rect::new(0, 0, WIDTH, 5);
        let p = plan(None, &[], &[], &[], &[], 0, area);
        assert!(p.lines.is_empty());
        let mcp = [McpSnapshot { name: "calc".into(), status: McpStatus::Idle }];
        let p = plan(None, &[], &[], &mcp, &[], 0, area);
        assert_eq!(p.lines.len(), 2);
        assert_eq!(p.lines[0].spans[0].content, "mcp");
        // Three sections at height 5 keep peers + mcp; wakes is clipped away.
        let wakes = [WakeSnapshot {
            id: "w1".into(),
            label: "w1 timer".into(),
            run_count: 0,
            next_fire_at: None,
            paused: false,
            error: None,
        }];
        let p = plan(None, &[Line::from(" ● pi online ")], &[], &mcp, &wakes, 0, area);
        assert_eq!(p.lines.len(), 5, "peers rows, blank, mcp header + row");
        assert!(!p.lines.iter().any(|l| l.spans.iter().any(|s| s.content == "wakes")));
    }
}
