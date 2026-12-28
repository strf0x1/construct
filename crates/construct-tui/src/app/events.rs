//! Fold live events into transcript blocks, turn state, totals and status, and
//! peer messages into their toast or hub notice. Historical replay uses
//! durable messages separately because streaming deltas are deliberately absent.

use super::App;
use crate::overlays::peers::Msg as PeerMsg;
use crate::theme;
use crate::transcript::Item;
use crate::turn::Phase;
use construct_core::agent::Event;
use construct_core::config::DEFAULT_EVERYDAY;
use construct_core::tools::ENABLE_TOOLS;
use std::time::Instant;

impl App {
    pub(crate) fn on_turn_refused(&mut self) {
        self.turn.refused();
    }

    pub(super) fn on_event(&mut self, ev: Event) {
        self.last_activity = Instant::now();
        self.recent_files.observe(&ev, &self.cwd);
        // Anything billed counts, a summary's included.
        self.totals.add(&ev);
        let any_tool = self.transcript.on_event(&ev, self.catalog.as_deref(), &mut self.motion);
        match ev {
            // The record, not the screen: the UI already shows what these carry.
            Event::Manifest(_)
            | Event::Head { .. }
            | Event::Permission(_)
            // Listed under their parent's row by the transcript.
            | Event::ChildTool(_)
            | Event::ChildToolStart(_)
            // Shown when the prompt is answered.
            | Event::Access { .. }
            | Event::Operation { .. }
            | Event::System { .. }
            | Event::User { .. }
            | Event::SessionName { .. }
            | Event::Recovered { .. }
            | Event::Memory { .. }
            // The user's own `/skill` line already says it.
            | Event::Invoke { .. }
            | Event::Assistant { .. }
            | Event::ToolResult { .. }
            | Event::Note { .. }
            | Event::DeckBoundary { .. }
            | Event::Nudge { .. }
            | Event::Request(_)
            | Event::ToolOutput { .. }
            | Event::Compacted { .. }
            // The turn it starts or joins says it.
            | Event::JobsDelivered(_)
            | Event::WakeReceived(_)
            | Event::WakesDelivered(_)
            | Event::LearnUsage(_) => {}
            Event::Submitted(_) => self.turn.submitted(),
            Event::TurnStart => {
                // The agent clears its cancel flag as a turn starts.
                self.quit_on_end = false;
                self.turn.start(Instant::now());
            }
            // Only an old session's journal holds one (ADR 0081: nothing routes now).
            Event::Route { groups, skills, source, ms, note } => {
                for g in &groups {
                    if !self.cfg.tools.fixed_surface() && !self.groups.contains(g) {
                        self.groups.push(g.clone());
                    }
                }
                if !skills.is_empty() || !groups.is_empty() {
                    let mut parts = vec![];
                    if !groups.is_empty() {
                        parts.push(format!("tools +{}", groups.join(" +")));
                    }
                    if !skills.is_empty() {
                        parts.push(format!("skills {}", skills.join(", ")));
                    }
                    self.transcript
                        .push(Item::Notice(theme::FAINT, format!("↳ {} · {source} {ms}ms", parts.join(" · "))));
                }
                if !note.is_empty() && note.contains("failed") {
                    self.transcript.push(Item::Notice(theme::YELLOW, note));
                }
            }
            Event::Opened => self.turn.opened(),
            Event::Reasoning { .. } => self.turn.set_phase(Phase::Thinking),
            Event::Text { text } => self.turn.wrote(text.len()),
            Event::ToolPending { name } => self.turn.set_phase(Phase::Tool(format!("preparing {name}"))),
            Event::ToolStart { name, .. } => self.turn.set_phase(Phase::Tool(name)),
            Event::ToolEnd { name, data, .. } => {
                // One line for what an edit of config.toml applied without asking (#555).
                let notice = data.as_ref().and_then(|d| d.get(construct_core::config_edit::NOTICE));
                if let Some(notice) = notice.and_then(|v| v.as_str()) {
                    self.transcript.push(Item::Notice(theme::ACCENT, notice.to_string()));
                }
                if name == ENABLE_TOOLS
                    && let Some(labels) = data.as_ref().and_then(|d| d.get("groups")).and_then(|v| v.as_array())
                {
                    for label in labels.iter().filter_map(|v| v.as_str()) {
                        if !self.cfg.tools.fixed_surface()
                            && !DEFAULT_EVERYDAY.contains(&label)
                            && !self.groups.iter().any(|g| g == label)
                        {
                            self.groups.push(label.to_string());
                        }
                    }
                }
                if !any_tool {
                    self.turn.set_phase(Phase::Waiting);
                }
            }
            Event::Usage { .. } => {
                let (old, now) = (self.context_pct, self.context_pct_now());
                self.context_pct = now;
                self.motion.gauge(old, now);
            }
            Event::Model(m) => {
                // `/effort` re-sends the model it already had; `/model` keeps the effort.
                let effort_only = m.model == self.cfg.model && m.effort != self.effort;
                self.effort = m.effort;
                if effort_only {
                    let now = super::listing::effort_label(m.effort);
                    self.transcript.push(Item::Notice(theme::ACCENT, format!("reasoning effort → {now}")));
                } else {
                    let model = m.model;
                    let _ = self.cfg.select_model(&model); // the agent switched, so it resolves
                    self.context_pct = self.context_pct_now();
                    let label = self.cfg.entry().map(|e| e.label.as_str()).filter(|l| !l.is_empty());
                    let what = label.map_or(model.clone(), |l| format!("{model} ({l})"));
                    let ctx = construct_core::models::short_tokens(m.context_window as u64);
                    self.transcript.push(Item::Notice(theme::ACCENT, format!("model → {what} · {ctx} ctx")));
                }
            }
            Event::PermissionMode { mode } => {
                if let Ok(m) = construct_core::config::PermissionMode::parse(&mode) {
                    self.permission_mode = m;
                    self.cfg.permissions.mode = m;
                }
                self.transcript.push(Item::Notice(theme::ACCENT, format!("permission mode → {mode}")));
            }
            Event::TurnEnd { steps, ms, interrupted, .. } => {
                self.turn.end();
                // The turn may have written a skill: list it if `/` is up.
                if self.composer.invalidate_palette() {
                    self.refresh_palette();
                }
                let secs = ms as f32 / 1000.0;
                if std::mem::take(&mut self.quit_on_end) && !interrupted {
                    // The ctrl-c came after the agent's last look: the turn
                    // finished anyway, so the key arms quit instead.
                    self.arm_quit();
                }
                if interrupted {
                    self.transcript.push(Item::Notice(theme::YELLOW, format!("■ interrupted after {secs:.1}s")));
                } else if steps > 1 {
                    self.transcript.push(Item::Notice(theme::FAINT, format!("· {steps} steps · {secs:.1}s")));
                }
            }
            Event::Error { message } => {
                self.turn.error();
                self.transcript.push(Item::Notice(theme::RED, format!("✗ {message}")));
            }
            Event::JobStart(_) => self.jobs_running += 1,
            Event::JobEnd(_) => self.jobs_running = self.jobs_running.saturating_sub(1),
            Event::Learn { status } => {
                if status.starts_with("learning") {
                    self.learning = Some((status, Instant::now()));
                } else {
                    self.learning = None;
                    self.toast = Some((status, theme::ACCENT2, Instant::now()));
                }
            }
        }
    }

    pub(crate) fn on_peer_msg(&mut self, msg: PeerMsg) {
        let Some((color, text, hub)) = self.peers.on(msg, self.catalog.as_deref()) else { return };
        if self.peers.focused().is_some() {
            self.toast = Some((text.clone(), color, Instant::now()));
        }
        if hub {
            self.transcript.push(Item::Notice(color, text));
        }
    }
}
