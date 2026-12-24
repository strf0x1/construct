//! Pinning and snapshot extraction for the Tool Inspector overlay: walks
//! [`Transcript`] blocks and emits flat inspectable rows with turn numbers,
//! wave numbers, raw arguments, outputs, child calls, and the best initial
//! selection for the current viewport.

use super::{Block, Kind, Status, Transcript};
use construct_core::tools::OutputKind;

/// Status of an inspectable entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InspectStatus {
    Running,
    Ok,
    Exit(i32),
    Err,
}

/// Summary of a child tool call (e.g. under `codemode` or a JS tool script).
#[derive(Debug, Clone)]
pub(crate) struct InspectChild {
    pub(crate) title: String,
    pub(crate) detail: String,
    pub(crate) status: InspectStatus,
    pub(crate) ms: u64,
}

/// Kind of inspectable entry.
#[derive(Debug, Clone)]
pub(crate) enum InspectKind {
    Tool {
        name: String,
        detail: String,
        args: String,
        out: OutputKind,
        diff: Option<(usize, usize)>,
        children: Vec<InspectChild>,
    },
    Reasoning,
}

/// One inspectable block (tool call or reasoning block) from the transcript.
#[derive(Debug, Clone)]
pub(crate) struct InspectItem {
    pub(crate) block_idx: usize,
    pub(crate) turn: usize,
    pub(crate) wave: usize,
    pub(crate) kind: InspectKind,
    pub(crate) status: InspectStatus,
    pub(crate) ms: u64,
    pub(crate) output: String,
    pub(crate) pinned: bool,
}

/// Snapshot passed to the Tool Inspector overlay when `Ctrl+O` opens it.
pub(crate) struct InspectSnapshot {
    pub(crate) items: Vec<InspectItem>,
    pub(crate) current_turn: usize,
    /// Index into `items` that should be highlighted initially.
    pub(crate) initial: usize,
}

impl From<Status> for InspectStatus {
    fn from(s: Status) -> Self {
        match s {
            Status::Running => Self::Running,
            Status::Ok => Self::Ok,
            Status::Exit(c) => Self::Exit(c),
            Status::Err => Self::Err,
        }
    }
}

impl Transcript {
    /// Pin or unpin one tool/reasoning block expanded in the transcript.
    /// Returns `(prev_body_rows, now_pinned)` for `motion` easing.
    pub(crate) fn toggle_pin(&mut self, block_idx: usize) -> Option<(usize, bool)> {
        if !self.blocks.get(block_idx).is_some_and(Block::is_expandable) {
            return None;
        }
        let prev = self.rows.get(block_idx).map_or(0, |r| r.len.saturating_sub(1));
        self.blocks[block_idx].edit_open = None;
        let now_pinned = if self.pinned.remove(&block_idx) {
            false
        } else {
            self.pinned.insert(block_idx);
            true
        };
        self.cache.clear();
        Some((prev, now_pinned))
    }

    /// Collect all tool and reasoning blocks for the Tool Inspector overlay,
    /// picking the latest item (or the item nearest the viewport bottom when
    /// scrolled up) as the initial selection.
    pub(crate) fn inspect_snapshot(&self) -> InspectSnapshot {
        let mut items = Vec::new();
        let mut turn = 0usize;
        let mut wave = 0usize;
        let mut in_wave = false;
        for (idx, b) in self.blocks.iter().enumerate() {
            match b.kind {
                Kind::User => {
                    turn += 1;
                    in_wave = false;
                }
                Kind::Tool => {
                    if !in_wave {
                        wave += 1;
                        in_wave = true;
                    }
                    let effective_turn = turn.max(1);
                    let diff = b.changes;
                    let ms = if b.status == Status::Running { b.started.elapsed().as_millis() as u64 } else { b.ms };
                    let children = b
                        .children
                        .iter()
                        .map(|c| InspectChild {
                            title: c.title.clone(),
                            detail: c.detail.clone(),
                            status: c.status.into(),
                            ms: if c.status == Status::Running { c.started.elapsed().as_millis() as u64 } else { c.ms },
                        })
                        .collect();
                    items.push(InspectItem {
                        block_idx: idx,
                        turn: effective_turn,
                        wave,
                        kind: InspectKind::Tool {
                            name: b.title.clone(),
                            detail: b.detail.clone(),
                            args: b.args.clone(),
                            out: b.out,
                            diff,
                            children,
                        },
                        status: b.status.into(),
                        ms,
                        output: b.text.clone(),
                        pinned: self.pinned.contains(&idx),
                    });
                }
                Kind::Reasoning => {
                    if !in_wave {
                        wave += 1;
                        in_wave = true;
                    }
                    let effective_turn = turn.max(1);
                    let ms = if b.status == Status::Running { b.started.elapsed().as_millis() as u64 } else { b.ms };
                    items.push(InspectItem {
                        block_idx: idx,
                        turn: effective_turn,
                        wave,
                        kind: InspectKind::Reasoning,
                        status: b.status.into(),
                        ms,
                        output: b.text.clone(),
                        pinned: self.pinned.contains(&idx),
                    });
                }
                Kind::Assistant => {
                    in_wave = false;
                }
                _ => {}
            }
        }
        let current_turn = items.last().map_or(turn.max(1), |it| it.turn);
        let initial = self.pick_initial(&items);
        InspectSnapshot { items, current_turn, initial }
    }

    /// Pick the latest item, or if scrolled up, the item nearest the bottom of
    /// the last rendered viewport.
    fn pick_initial(&self, items: &[InspectItem]) -> usize {
        if items.is_empty() {
            return 0;
        }
        if self.scroll == 0 || self.last_view_end == 0 {
            // Prefer the last tool item over trailing reasoning when possible.
            return items.iter().rposition(|it| matches!(it.kind, InspectKind::Tool { .. })).unwrap_or(items.len() - 1);
        }
        let view_end = self.last_view_end;
        items
            .iter()
            .enumerate()
            .filter(|(_, it)| matches!(it.kind, InspectKind::Tool { .. }))
            .filter(|(_, it)| self.rows.get(it.block_idx).is_some_and(|p| p.start < view_end))
            .map(|(i, _)| i)
            .next_back()
            .unwrap_or(items.len() - 1)
    }
}
