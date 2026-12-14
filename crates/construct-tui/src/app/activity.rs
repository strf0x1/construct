//! The activity line above the input: what the running turn is doing, how
//! long it has run, and a plain warning when the model has gone quiet. It
//! reads only `Turn`, so a turn that is sent but not started says so.

use super::App;
use crate::motion;
use crate::theme;
use crate::turn::Phase;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

impl App {
    pub(super) fn activity(&self, phase: f32) -> Line<'static> {
        if let Some(f) = self.peers.focused() {
            if f.working {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                let mut label = format!("{} is working", f.id);
                if let Some(step) = f.activity {
                    label.push_str(&format!(" · {step}"));
                }
                let mut spans =
                    vec![Span::styled(format!("  {} ", theme::spinner(phase)), Style::new().fg(theme::CYAN))];
                spans.extend(theme::shimmer(&label, phase, theme::DIM, theme::CYAN));
                if let Some(s) = f.started_at {
                    spans.push(Span::styled(format!("  {}", span_fmt(now.saturating_sub(s))), theme::faint()));
                }
                if let Some(l) = f.last_at {
                    let quiet = now.saturating_sub(l);
                    if quiet >= 10 {
                        spans.push(Span::styled(format!(" · last event {} ago", span_fmt(quiet)), theme::faint()));
                    }
                }
                spans.push(Span::styled("  esc to cancel", theme::faint()));
                return Line::from(spans);
            }
            if self.turn.busy() {
                return Line::from(Span::styled("  ◆ local session working in background", theme::faint()));
            }
            return Line::default();
        }
        if !self.turn.busy() {
            return self.transcript.edit_summary();
        }
        let since = self.last_activity.elapsed().as_secs_f32();
        let running = self.turn.running();
        let phase_now = running.map(|r| &r.phase);
        let mut label = match phase_now {
            Some(Phase::Waiting) => "waiting for model".to_string(),
            Some(Phase::Thinking) => "thinking".to_string(),
            Some(Phase::Writing) => "writing".to_string(),
            Some(Phase::Tool(n)) => format!("running {n}"),
            // Sent, and the worker has not started it yet.
            None => "starting".to_string(),
        };
        // The rule's comet wears the same color (`motion::hue`).
        let (mut base, mut hi) = (theme::DIM, motion::hue(phase_now).0);
        // Silence from the model reads as "broken"; say so plainly instead.
        if since > 6.0 && !matches!(phase_now, Some(Phase::Tool(_))) {
            label = format!("{label} · no output for {since:.0}s");
            base = theme::YELLOW;
            hi = Color::Rgb(255, 230, 180);
        }
        let mut spans = vec![Span::styled(format!("  {} ", theme::spinner(phase)), Style::new().fg(hi))];
        spans.extend(theme::shimmer(&label, phase, base, hi));
        if let Some(r) = running {
            let total = r.started.elapsed().as_secs_f32();
            spans.push(Span::styled(format!("  {total:.1}s"), theme::faint()));
            if r.phase == Phase::Writing && total > 0.5 {
                spans.push(Span::styled(format!(" · {:.0} chars/s", r.chars as f32 / total), theme::faint()));
            }
        }
        spans.push(Span::styled("  esc to interrupt", theme::faint()));
        Line::from(spans)
    }
}

fn span_fmt(s: u64) -> String {
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m{:02}s", s / 60, s % 60),
        _ => format!("{}h{:02}m", s / 3600, (s % 3600) / 60),
    }
}
