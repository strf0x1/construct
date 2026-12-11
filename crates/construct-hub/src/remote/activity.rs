//! Live turn progress tracker for a remote peer session: start time, latest
//! event timestamp, and a short label for the active step (`bash du -sh`,
//! `writing`, `thinking`).
//!
//! The design choice: updated from the lossless ACP event stream the hub
//! already receives, so both `peer status` and the TUI activity line show live
//! elapsed time and current step with zero polling of the peer itself.

use crate::view::Activity;
use construct_core::event::Event;
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Default)]
pub(super) struct Tracker {
    started_at: Option<u64>,
    last_at: Option<u64>,
    detail: Option<String>,
}

impl Tracker {
    pub(super) fn clear(&mut self) {
        self.started_at = None;
        self.last_at = None;
        self.detail = None;
    }

    pub(super) fn start(&mut self) {
        let t = now_secs();
        self.started_at = Some(t);
        self.last_at = Some(t);
        self.detail = Some("starting".into());
    }

    pub(super) fn snapshot(&self) -> Option<Activity> {
        (self.started_at.is_some() || self.detail.is_some()).then(|| Activity {
            started_at: self.started_at,
            last_at: self.last_at,
            detail: self.detail.clone(),
        })
    }

    pub(super) fn on_event(&mut self, ev: &Event) {
        let label = match ev {
            Event::TurnStart => Some("starting".into()),
            Event::Route { .. } | Event::Opened => Some("waiting for model".into()),
            Event::Reasoning { .. } => Some("thinking".into()),
            Event::Text { .. } => Some("writing".into()),
            Event::ToolPending { name } => Some(format!("preparing {name}")),
            Event::ToolStart { name, args, .. } => Some(short_tool(name, args)),
            Event::ToolOutput { .. } => {
                let t = now_secs();
                self.started_at.get_or_insert(t);
                self.last_at = Some(t);
                return;
            }
            Event::ToolEnd { name, .. } => Some(format!("finished {name}")),
            Event::TurnEnd { .. } => {
                self.clear();
                return;
            }
            _ => None,
        };
        if let Some(d) = label {
            let t = now_secs();
            self.started_at.get_or_insert(t);
            self.last_at = Some(t);
            self.detail = Some(d);
        }
    }
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn short_tool(name: &str, args: &str) -> String {
    let v = serde_json::from_str::<Value>(args).unwrap_or_default();
    let arg = v.as_object().and_then(|o| o.values().find_map(|x| x.as_str())).unwrap_or("");
    if arg.is_empty() {
        name.to_string()
    } else {
        format!("{name} {}", construct_core::text::truncate(&arg.replace('\n', " "), 48))
    }
}
