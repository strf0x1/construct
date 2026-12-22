//! A config edit's diff in the permission panel (#555, ADR 0098): added
//! lines green, removed lines and a loosening's effect red, a secret's new
//! destination amber, and every secret name in bold wherever it appears.
//!
//! The design choice: the secret name is what the user must not miss, so it
//! is styled on its own rather than left to the color of the line holding it.

use crate::text::wrap;
use crate::theme;
use construct_core::config_edit::DANGER_PREFIX;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

/// `detail` (`+ `, `- `, `! `, `= `, a red effect line and context lines)
/// as panel rows `w` wide.
pub(super) fn lines(detail: &str, secrets: &[String], w: usize) -> Vec<Line<'static>> {
    let mut out = vec![];
    for line in detail.lines() {
        let color = if line.starts_with(DANGER_PREFIX) {
            theme::RED
        } else {
            match line.get(..2) {
                Some("+ ") => theme::GREEN,
                Some("- ") => theme::RED,
                Some("! ") => theme::YELLOW,
                Some("= ") => theme::ACCENT,
                _ => theme::DIM,
            }
        };
        let base = Style::new().fg(color);
        out.extend(wrap(emphasized(line, secrets, base), w, vec![Span::raw("  ")], vec![Span::raw("    ")]));
    }
    out
}

/// `line` in `base`, with each secret name in it bold and underlined.
fn emphasized(line: &str, secrets: &[String], base: Style) -> Vec<Span<'static>> {
    let strong = base.add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
    let mut spans = vec![];
    let mut rest = line;
    while let Some((at, name)) =
        secrets.iter().filter(|s| !s.is_empty()).filter_map(|s| rest.find(s.as_str()).map(|i| (i, s))).min()
    {
        let (before, after) = rest.split_at(at);
        if !before.is_empty() {
            spans.push(Span::styled(before.to_string(), base));
        }
        spans.push(Span::styled(name.clone(), strong));
        rest = after.get(name.len()..).unwrap_or_default();
    }
    if !rest.is_empty() {
        spans.push(Span::styled(rest.to_string(), base));
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_name_is_bold_wherever_it_appears() {
        let spans = emphasized("! sends MAIN_KEY to https://x/v1 (MAIN_KEY)", &["MAIN_KEY".into()], Style::new());
        let bold: Vec<&str> = spans
            .iter()
            .filter(|s| s.style.add_modifier.contains(Modifier::BOLD))
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(bold, ["MAIN_KEY", "MAIN_KEY"]);
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "! sends MAIN_KEY to https://x/v1 (MAIN_KEY)");
    }

    #[test]
    fn lines_are_colored_by_what_they_do() {
        let rows = lines(
            "  [sandbox]\n- allow_read = []\n+ allow_read = [\"/srv\"]\n= tools may read /srv\n✗ tools run with your own permissions",
            &[],
            80,
        );
        let fg = |i: usize| rows[i].spans.last().and_then(|s| s.style.fg);
        assert_eq!(
            (fg(0), fg(1), fg(2), fg(3), fg(4)),
            (Some(theme::DIM), Some(theme::RED), Some(theme::GREEN), Some(theme::ACCENT), Some(theme::RED))
        );
    }
}
