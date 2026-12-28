//! Edit disclosure in the transcript. A click overrides the current global
//! display until the next Alt+O. Inspector pins survive opening all edits.

use super::{Status, Transcript};

/// One recorded file edit hunk block for the `/diff` popout (#74).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionDiff {
    pub(crate) path: String,
    pub(crate) added: usize,
    pub(crate) removed: usize,
    pub(crate) text: String,
}
use crate::motion::Motion;
use crate::theme;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

impl Transcript {
    pub(crate) fn session_diffs(&self) -> Vec<SessionDiff> {
        self.blocks
            .iter()
            .filter(|b| b.status == Status::Ok && !b.text.is_empty())
            .filter_map(|b| {
                b.changes.map(|(added, removed)| SessionDiff {
                    path: b.detail.clone(),
                    added,
                    removed,
                    text: b.text.clone(),
                })
            })
            .collect()
    }
    fn edits(&self) -> impl Iterator<Item = (usize, (usize, usize))> + '_ {
        self.blocks.iter().enumerate().filter_map(|(i, b)| b.changes.map(|counts| (i, counts)))
    }

    fn edit_open(&self, i: usize) -> bool {
        self.blocks[i].edit_open.unwrap_or(self.expand) || self.pinned.contains(&i)
    }

    pub(crate) fn edit_summary(&self) -> Line<'static> {
        let (mut edits, mut added, mut removed) = (0, 0, 0);
        let mut open = true;
        for (i, (a, r)) in self.edits() {
            edits += 1;
            added += a;
            removed += r;
            open &= self.edit_open(i);
        }
        if edits == 0 {
            return Line::default();
        }
        let arrow = if open { "▾" } else { "▸" };
        let label = if edits == 1 { "edit" } else { "edits" };
        Line::from(vec![
            Span::styled(format!("  {arrow} {edits} {label}"), Style::new().fg(theme::SOFT)),
            Span::styled(format!("  +{added}"), Style::new().fg(theme::GREEN)),
            Span::styled(format!(" −{removed}"), Style::new().fg(theme::RED)),
        ])
    }

    /// Header locations are transcript rows, before viewport clipping and padding.
    pub(crate) fn edit_headers(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.edits().filter_map(|(i, _)| self.rows.get(i).map(|place| (i, place.start)))
    }

    pub(crate) fn toggle_edits(&mut self, target: Option<usize>, motion: &mut Motion) {
        let edits: Vec<_> = self.edits().map(|(i, _)| i).filter(|i| target.is_none_or(|t| *i == t)).collect();
        let open = edits.iter().any(|&i| !self.edit_open(i));
        self.reveal_edit = edits.last().copied().filter(|_| open);
        if target.is_none() {
            self.scroll = 0;
        }
        let mut heights = Vec::new();
        for i in edits {
            if !open {
                self.pinned.remove(&i);
            }
            self.blocks[i].edit_open = Some(open);
            if let Some(place) = self.rows.get(i) {
                heights.push((i, place.len.saturating_sub(1)));
            }
        }
        motion.toggle_expand(heights);
    }
}
