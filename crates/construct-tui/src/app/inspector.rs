//! Bridging [`Transcript`]'s inspect snapshot into the Tool Inspector overlay
//! without coupling `overlays` directly to `transcript`'s internal types.

use super::App;
use crate::overlays::inspector::{
    Child as InspectorChild, Inspector, Item as InspectorItem, Kind as InspectorKind, Status as InspectorStatus,
};
use crate::theme;
use crate::transcript::{InspectKind, InspectStatus};
use std::time::Instant;

impl App {
    pub(super) fn open_inspector(&mut self) {
        let snap = self.transcript.inspect_snapshot();
        if snap.items.is_empty() {
            self.toast = Some(("no tool calls yet".into(), theme::DIM, Instant::now()));
            return;
        }
        let map_status = |s: InspectStatus| match s {
            InspectStatus::Running => InspectorStatus::Running,
            InspectStatus::Ok => InspectorStatus::Ok,
            InspectStatus::Exit(c) => InspectorStatus::Exit(c),
            InspectStatus::Err => InspectorStatus::Err,
        };
        let items = snap
            .items
            .into_iter()
            .map(|it| InspectorItem {
                block_idx: it.block_idx,
                turn: it.turn,
                wave: it.wave,
                kind: match it.kind {
                    InspectKind::Tool { name, detail, args, out, diff, children } => InspectorKind::Tool {
                        name,
                        detail,
                        args,
                        out,
                        diff,
                        children: children
                            .into_iter()
                            .map(|c| InspectorChild {
                                title: c.title,
                                detail: c.detail,
                                status: map_status(c.status),
                                ms: c.ms,
                            })
                            .collect(),
                    },
                    InspectKind::Reasoning => InspectorKind::Reasoning,
                },
                status: map_status(it.status),
                ms: it.ms,
                output: it.output,
                pinned: it.pinned,
            })
            .collect();
        self.inspector = Some(Inspector::open(items, snap.current_turn, snap.initial));
    }
}
