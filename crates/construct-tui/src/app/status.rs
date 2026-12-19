//! The status line's counters: `ctx ▰▰▱▱▱ 37% · billed ↑487k ↓6.2k · cache 20% · $0.123`.
//!
//! The design choice: the window and the bill are separate readings, so
//! they read apart. `ctx` (how full the window is now) comes first with a
//! meter that warms as it fills; `billed` is every token sent and received
//! over the session, which grows far past the window because each request
//! resends the history. Labels are faint, numbers a soft gray, and only a
//! filling window ever gets loud.

use super::App;
use crate::overlays::peers::Focused;
use crate::theme;
use construct_core::journal::{Totals, human};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

/// Cells in the `ctx` meter.
const METER: u64 = 5;

/// Below this width the counters drop the meter and the `billed` label, so
/// a toast or the model name keeps some room.
const COMPACT_BELOW: usize = 100;

/// The counters; `ctx` once a request has said how big the prompt is.
/// `router`: the model is a router, so the window is a guess (`~37%`).
/// `compact`: `ctx 37% · ↑487k ↓6.2k · …`, for a narrow terminal.
fn counters(t: &Totals, context_pct: u64, router: bool, compact: bool) -> Vec<Span<'static>> {
    let mut out = vec![];
    let sep = || Span::styled(" · ", theme::faint());
    if t.last_prompt > 0 {
        let c = ctx_color(context_pct);
        let filled = context_pct.div_ceil(100 / METER).min(METER) as usize;
        out.push(Span::styled("ctx", theme::faint()));
        if !compact {
            out.push(Span::raw(" "));
            out.push(Span::styled("▰".repeat(filled), Style::new().fg(c)));
            let empty = theme::lerp(theme::FAINT, theme::DIM, 0.5);
            out.push(Span::styled("▱".repeat(METER as usize - filled), Style::new().fg(empty)));
        }
        out.push(Span::styled(
            format!(" {}", construct_core::journal::share(context_pct, t.last_prompt, router)),
            Style::new().fg(c),
        ));
        out.push(sep());
    }
    let u = t.billed();
    if !compact {
        out.push(Span::styled("billed ", theme::faint()));
    }
    out.push(Span::styled("↑", theme::faint()));
    out.push(Span::styled(human(u.prompt_tokens), soft()));
    out.push(Span::styled(" ↓", theme::faint()));
    out.push(Span::styled(human(u.completion_tokens), soft()));
    out.push(sep());
    out.push(Span::styled("cache ", theme::faint()));
    let hit = u.hit_rate();
    out.push(Span::styled(
        format!("{:.0}%", hit * 100.0),
        Style::new().fg(theme::lerp(theme::SOFT, theme::CYAN, hit as f32)),
    ));
    if let Some(c) = u.cost {
        out.push(sep());
        let cost = if c == 0.0 { "$0".to_string() } else { format!("${c:.3}") };
        out.push(Span::styled(cost, Style::new().fg(theme::lerp(theme::SOFT, theme::GREEN, 0.55))));
    }
    out
}

fn soft() -> Style {
    Style::new().fg(theme::SOFT)
}

/// Calm blue while there is room, soft amber from half full, amber once
/// compaction is near (it starts at 70% by default), red past 90%.
fn ctx_color(pct: u64) -> Color {
    match pct {
        0..50 => theme::lerp(theme::DIM, theme::ACCENT, 0.7),
        50..70 => theme::lerp(theme::DIM, theme::YELLOW, 0.6),
        70..90 => theme::YELLOW,
        _ => theme::RED,
    }
}

impl App {
    /// The status line's note while background jobs run.
    fn jobs_span(&self, phase: f32) -> Option<Span<'static>> {
        (self.jobs_running > 0).then(|| {
            let s = if self.jobs_running == 1 { "" } else { "s" };
            Span::styled(
                format!("◆ {} job{s} running  ", self.jobs_running),
                Style::new().fg(theme::pulse(phase, theme::FAINT, theme::ACCENT2)),
            )
        })
    }

    /// The bottom line. The counters and the session id are never dropped:
    /// the toast and then the group labels give way first, then the model
    /// name is cut.
    pub(super) fn status(&self, width: usize, phase: f32) -> Line<'static> {
        if let Some(f) = self.peers.focused() {
            return self.peer_status(&f, width, phase);
        }
        let router = self.cfg.on_router();
        let compact = width < COMPACT_BELOW;
        let mut must = counters(&self.totals, self.motion.gauge_shown(self.context_pct), router, compact);
        let scroll = self.transcript.scroll();
        if scroll > 0 {
            must.push(Span::styled(format!(" · scrolled {scroll}"), Style::new().fg(theme::CYAN)));
        }
        if !self.session.is_empty() {
            must.push(Span::styled(format!(" · {}", short_session(&self.session)), theme::faint()));
        }
        must.push(Span::raw(" "));
        let w = |v: &[Span<'static>]| v.iter().map(|s| s.content.width()).sum::<usize>();
        let must_w = w(&must);
        // The branch is centered in the gap left by the model and the counters.
        let branch = self.branch_name().map(|b| crate::text::fit(&format!("⎇ {b}"), (width / 3).max(6)));
        let branch_w = branch.as_ref().map_or(0, |b| b.width());
        let branch_reserve = if branch.is_some() { branch_w + 2 } else { 0 };
        // What is left of the line after a minimal model name (" ◆ " + 8) and
        // the branch's place.
        let mut spare = width.saturating_sub(must_w + 11 + branch_reserve);
        let mut extras: Vec<Span<'static>> = vec![];
        let toast = if let Some((s, _)) = &self.learning {
            Some(Span::styled(format!("◇ {s}  "), Style::new().fg(theme::pulse(phase, theme::FAINT, theme::ACCENT2))))
        } else if let Some((t, c, at)) = &self.toast
            && at.elapsed() < Duration::from_secs(6)
        {
            Some(Span::styled(format!("◇ {}  ", construct_core::text::truncate(t, 60)), Style::new().fg(*c)))
        } else {
            self.jobs_span(phase)
        };
        let groups =
            (!self.groups.is_empty()).then(|| Span::styled(format!("{}  ", self.groups.join(" ")), theme::faint()));
        // The toast is cut to what is left (it is a hint); groups show whole or not at all.
        if let Some(sp) = toast {
            let sw = sp.content.width();
            if sw <= spare {
                spare -= sw;
                extras.push(sp);
            } else if spare >= 12 {
                let keep: String = sp.content.chars().take(spare - 3).collect();
                spare = 0;
                extras.push(Span::styled(format!("{keep}…  "), sp.style));
            }
        }
        if let Some(sp) = groups
            && sp.content.width() <= spare
        {
            extras.push(sp);
        }
        let mode_badge = match self.permission_mode {
            construct_core::config::PermissionMode::Default => None,
            construct_core::config::PermissionMode::Auto => {
                Some((Span::styled(" · ", theme::faint()), Span::styled("[auto]", Style::new().fg(theme::CYAN))))
            }
            construct_core::config::PermissionMode::Strict => {
                Some((Span::styled(" · ", theme::faint()), Span::styled("[strict]", Style::new().fg(theme::YELLOW))))
            }
        };
        // A machine that can't sandbox commands says so for the whole session (ADR 0087).
        let sandbox_badge = self.cfg.sandbox.fallback_in_force().map(|f| {
            let (word, color) = match f {
                construct_core::config::SandboxFallback::Off => ("[sandbox off]", theme::RED),
                _ => ("[no sandbox]", theme::YELLOW),
            };
            (Span::styled(" · ", theme::faint()), Span::styled(word, Style::new().fg(color)))
        });
        let badges: Vec<_> = mode_badge.into_iter().chain(sandbox_badge).collect();
        let badge_w: usize = badges.iter().map(|(a, b)| a.content.width() + b.content.width()).sum();
        let right_w = w(&extras) + must_w;
        let model_room = width.saturating_sub(right_w + 3 + 1 + badge_w);
        let model = self.cfg.qualified_model();
        let model = if model.width() <= model_room {
            model
        } else {
            let keep = model_room.saturating_sub(1);
            let mut m: String = model.chars().take(keep).collect();
            m.push('…');
            m
        };
        let mut left = vec![Span::styled(" ◆ ", Style::new().fg(theme::ACCENT2)), Span::styled(model, theme::dim())];
        for (sep, badge) in badges {
            left.push(sep);
            left.push(badge);
        }
        let lw = w(&left);
        let mut spans = left;
        let gap = width.saturating_sub(lw + right_w);
        // Keep at least two columns on each side of the branch; it shortens
        // before it touches the model or the counters.
        if let Some(b) = branch
            && gap > 4
        {
            let b = crate::text::fit(&b, gap - 4);
            let bw = b.width();
            let before = gap.saturating_sub(bw) / 2;
            let after = gap.saturating_sub(bw + before);
            spans.push(Span::raw(" ".repeat(before)));
            if let Some(name) = b.strip_prefix("⎇ ") {
                spans.push(Span::styled("⎇ ", theme::faint()));
                spans.push(Span::styled(name.to_string(), Style::new().fg(theme::CYAN)));
            } else {
                spans.push(Span::styled(b, Style::new().fg(theme::CYAN)));
            }
            spans.push(Span::raw(" ".repeat(after)));
        } else {
            spans.push(Span::raw(" ".repeat(gap)));
        }
        spans.extend(extras);
        spans.extend(must);
        Line::from(spans)
    }

    /// Status line while focused on a remote peer: cyan peer badge + peer model
    /// on the left, toast and peer counters/scroll/session on the right.
    fn peer_status(&self, f: &Focused<'_>, width: usize, _phase: f32) -> Line<'static> {
        let compact = width < COMPACT_BELOW;
        // Remote context window isn't always known locally; omit the ctx meter
        // rather than drawing a bogus <1% bar, and keep exact billed/cache/cost.
        let mut billed_only = f.totals.clone();
        billed_only.last_prompt = 0;
        let mut must = counters(&billed_only, 0, false, compact);
        if f.scroll > 0 {
            must.push(Span::styled(format!(" · scrolled {}", f.scroll), Style::new().fg(theme::CYAN)));
        }
        if let Some(sid) = f.session {
            must.push(Span::styled(format!(" · {}", short_session(sid)), theme::faint()));
        }
        must.push(Span::raw(" "));
        let w = |v: &[Span<'static>]| v.iter().map(|s| s.content.width()).sum::<usize>();
        let must_w = w(&must);
        let mut extras: Vec<Span<'static>> = vec![];
        if let Some((t, c, at)) = &self.toast
            && at.elapsed() < Duration::from_secs(6)
        {
            let spare = width.saturating_sub(must_w + 18);
            if spare >= 12 {
                extras.push(Span::styled(
                    format!("◇ {}  ", construct_core::text::truncate(t, spare.saturating_sub(4))),
                    Style::new().fg(*c),
                ));
            }
        }
        let right_w = w(&extras) + must_w;
        let mut left = vec![
            Span::styled(" ⇄ ", Style::new().fg(theme::CYAN).add_modifier(Modifier::BOLD)),
            Span::styled(f.id.to_string(), Style::new().fg(theme::CYAN).add_modifier(Modifier::BOLD)),
        ];
        if let Some(m) = f.model {
            let short = m.rsplit('/').next().unwrap_or(m);
            let label = if f.model_set { format!(" · {short} (hub)") } else { format!(" · {short}") };
            let st = if f.model_set { Style::new().fg(theme::ACCENT2) } else { theme::dim() };
            if w(&left) + label.width() + right_w < width {
                left.push(Span::styled(label, st));
            }
        }
        let lw = w(&left);
        let mut spans = left;
        spans.push(Span::raw(" ".repeat(width.saturating_sub(lw + right_w))));
        spans.extend(extras);
        spans.extend(must);
        Line::from(spans)
    }
}

/// A session id (`20261023-034723-c3ca`) without its date: enough to tell
/// sessions apart on the status line. `/status` has the whole id.
fn short_session(id: &str) -> String {
    id.split_once('-').map_or(id, |(_, rest)| rest).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use construct_core::event::Event;

    fn text(spans: &[Span]) -> String {
        spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn reads_window_then_bill() {
        let mut t = Totals::default();
        t.add(&Event::Usage {
            prompt: 48_000,
            completion: 6_200,
            cached: 12_000,
            cache_write: 0,
            cost: Some(0.1234),
            served: None,
        });
        assert_eq!(text(&counters(&t, 37, false, false)), "ctx ▰▰▱▱▱ 37% · billed ↑48.0k ↓6.2k · cache 25% · $0.123");
        assert_eq!(text(&counters(&t, 37, true, false)), "ctx ▰▰▱▱▱ ~37% · billed ↑48.0k ↓6.2k · cache 25% · $0.123");
        assert_eq!(text(&counters(&t, 37, false, true)), "ctx 37% · ↑48.0k ↓6.2k · cache 25% · $0.123");
    }

    #[test]
    fn before_any_request_there_is_no_window_and_free_is_zero() {
        assert_eq!(text(&counters(&Totals::default(), 0, false, false)), "billed ↑0 ↓0 · cache 0%");
        let mut t = Totals::default();
        t.add(&Event::Usage { prompt: 10, completion: 1, cached: 0, cache_write: 0, cost: Some(0.0), served: None });
        assert_eq!(text(&counters(&t, 0, false, false)), "ctx ▱▱▱▱▱ <1% · billed ↑10 ↓1 · cache 0% · $0");
    }

    #[test]
    fn the_meter_fills_and_warms() {
        let mut t = Totals::default();
        t.add(&Event::Usage { prompt: 1, completion: 0, cached: 0, cache_write: 0, cost: None, served: None });
        let meter = |p| text(&counters(&t, p, false, false)).split(' ').nth(1).unwrap().to_string();
        assert_eq!(meter(1), "▰▱▱▱▱");
        assert_eq!(meter(100), "▰▰▰▰▰");
        assert_eq!(ctx_color(90), theme::RED);
        assert_eq!(ctx_color(75), theme::YELLOW);
        assert_ne!(ctx_color(60), ctx_color(10));
    }
}
