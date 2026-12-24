//! The calls a tool made, listed under its row (#267, ADR 0080): a code-mode
//! program's or a tool script's `ctx.tools` calls, each with its status,
//! the argument its tool's display hints name, and its time.
//!
//! The design choice: a child is a line under its parent, never a block of
//! its own, so the transcript keeps one block per call the model made and
//! the parent's answer stays its output. A child appears when it starts
//! (`Event::ChildToolStart`, live only) and settles on its journaled
//! `Event::ChildTool`; a resumed session has only the latter, so a child
//! can also appear already settled. Collapsed, only the latest few show.

use super::{Block, Status};
use crate::text::fit;
use crate::theme;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use std::time::Instant;
use unicode_width::UnicodeWidthStr;

/// Children listed under a collapsed parent: the latest ones.
const SHOWN: usize = 6;

pub(super) struct Child {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) detail: String,
    pub(super) status: Status,
    pub(super) started: Instant,
    pub(super) ms: u64,
}

impl Block {
    /// A child call started under this block.
    pub(super) fn start_child(&mut self, id: &str, title: &str, detail: String) {
        if self.children.iter().any(|c| c.id == id) {
            return;
        }
        let c = Child {
            id: id.into(),
            title: title.into(),
            detail,
            status: Status::Running,
            started: Instant::now(),
            ms: 0,
        };
        self.children.push(c);
        self.version += 1;
    }

    /// A child call ended: settle it, or list it settled if its start was
    /// never seen (a replayed journal).
    pub(super) fn end_child(&mut self, id: &str, title: &str, detail: String, ok: bool, ms: u64) {
        if !self.children.iter().any(|c| c.id == id) {
            self.start_child(id, title, detail);
        }
        if let Some(c) = self.children.iter_mut().find(|c| c.id == id) {
            c.status = if ok { Status::Ok } else { Status::Err };
            c.ms = ms;
        }
        self.version += 1;
    }

    /// Mark children still running as failed: their parent ended without
    /// them (a cancelled or interrupted turn).
    pub(super) fn settle_children(&mut self) {
        for c in self.children.iter_mut().filter(|c| c.status == Status::Running) {
            c.status = Status::Err;
            c.ms = c.started.elapsed().as_millis() as u64;
        }
    }

    /// The child lines, `├`/`└` under the header; collapsed, the latest
    /// `SHOWN` after a count of the earlier ones.
    pub(super) fn render_children(&self, w: usize, phase: f32, expand: bool, out: &mut Vec<Line<'static>>) {
        let n = self.children.len();
        let skip = if expand { 0 } else { n.saturating_sub(SHOWN) };
        if skip > 0 {
            let line = format!("    ┆ {skip} earlier call{} (ctrl+o)", if skip == 1 { "" } else { "s" });
            out.push(Line::from(Span::styled(line, theme::faint())));
        }
        for (i, c) in self.children.iter().enumerate().skip(skip) {
            let (icon, color) = match c.status {
                Status::Running => (theme::spinner(phase).to_string(), theme::YELLOW),
                Status::Ok => ("✓".into(), theme::GREEN),
                Status::Exit(_) => ("✗".into(), theme::YELLOW),
                Status::Err => ("✗".into(), theme::RED),
            };
            let time = match c.status {
                Status::Running => format!(" {:.1}s", c.started.elapsed().as_secs_f32()),
                _ if c.ms >= 1000 => format!(" {:.1}s", c.ms as f32 / 1000.0),
                _ => format!(" {}ms", c.ms),
            };
            let branch = if i + 1 == n { "    └ " } else { "    ├ " };
            let room = w.saturating_sub(branch.width() + 3 + c.title.width() + time.width());
            out.push(Line::from(vec![
                Span::styled(branch, theme::faint()),
                Span::styled(format!("{icon} "), Style::new().fg(color)),
                Span::styled(c.title.clone(), Style::new().fg(theme::ACCENT)),
                Span::raw(" "),
                Span::styled(fit(&c.detail, room), theme::dim()),
                Span::styled(time, theme::faint()),
            ]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Transcript;
    use crate::motion::Motion;
    use construct_core::agent::Event;
    use construct_core::event::payload::{ChildTool, ChildToolStart};
    use construct_core::journal::Entry;
    use construct_core::tools::OutputKind;

    fn screen(t: &mut Transcript) -> String {
        let (lines, _, _) = t.frame(100, 40, 0.0, &mut Motion::default(), None);
        let text: Vec<String> =
            lines.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>()).collect();
        text.join("\n")
    }

    fn start() -> Event {
        Event::ToolStart { id: "c1".into(), name: "codemode".into(), args: r#"{"code":"return 1"}"#.into() }
    }

    fn ended(id: &str, name: &str, ok: bool) -> Event {
        let args = r#"{"path":"a.txt"}"#.into();
        let (parent, id, name) = ("c1".into(), id.into(), name.into());
        Event::ChildTool(ChildTool { parent, id, name, args, ok, output: String::new(), ms: 3, code: None })
    }

    #[test]
    fn a_resumed_session_lists_the_children_it_journaled() {
        let end = Event::ToolEnd {
            id: "c1".into(),
            name: "codemode".into(),
            ok: true,
            output: "1".into(),
            ms: 9,
            kind: OutputKind::Plain,
            data: None,
            code: None,
            images: vec![],
        };
        let events = [start(), ended("c1.1", "read", true), ended("c1.2", "grep", false), end];
        let entries: Vec<Entry> =
            events.into_iter().enumerate().map(|(i, event)| Entry { seq: i as i64, at_ms: 0, event }).collect();
        let mut t = Transcript::default();
        t.replay(&entries, None, false);
        let s = screen(&mut t);
        assert!(s.contains("├ ✓ read"), "{s}");
        assert!(s.contains("└ ✗ grep"), "{s}");
    }

    #[test]
    fn a_child_still_running_when_the_turn_ends_is_failed() {
        let mut t = Transcript::default();
        let mut m = Motion::default();
        t.on_event(&start(), None, &mut m);
        let (parent, id, name, args) = ("c1".into(), "c1.1".into(), "bash".into(), "{}".into());
        let child = Event::ChildToolStart(ChildToolStart { parent, id, name, args });
        t.on_event(&child, None, &mut m);
        let running = screen(&mut t);
        assert!(running.contains("└ ") && !running.contains("└ ✓") && !running.contains("└ ✗"), "{running}");
        let end =
            Event::TurnEnd { steps: 1, prompt: 0, completion: 0, ms: 5, interrupted: true, cached: 0, cost: None };
        t.on_event(&end, None, &mut m);
        assert!(screen(&mut t).contains("└ ✗ bash"));
    }
}
