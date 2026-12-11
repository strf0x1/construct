//! Sanitize remote peer events before rendering them in the local TUI and
//! fold them into the peer's [`Transcript`] and usage [`Totals`].
//!
//! The design choice: every string coming from a remote peer passes through
//! [`clean`] (stripping control characters other than `\n`) so a compromised
//! peer can never inject terminal escape sequences into the operator's screen,
//! while still reusing the native markdown, diff, tool and child-call widgets.

use crate::motion::Motion;
use crate::theme;
use crate::transcript::{Item, Transcript};
use construct_core::event::{Event, Submission};
use construct_core::journal::Totals;
use construct_core::tools::Catalog;

/// Like `clean`, but preserves `\t` (used by `read` line numbers and code)
/// while still escaping every other control character (ESC, CR, BEL, etc.).
fn clean(text: &str) -> String {
    text.chars()
        .flat_map(|c| if c.is_control() && !matches!(c, '\n' | '\t') { c.escape_default().collect() } else { vec![c] })
        .collect()
}

/// Fold one remote `Event` into `transcript` and `totals` after sanitizing
/// every peer-supplied string.
pub(super) fn apply(transcript: &mut Transcript, totals: &mut Totals, ev: Event, catalog: Option<&Catalog>) {
    totals.add(&ev);
    let ev = sanitize(ev);
    let mut no_motion = Motion::default();
    match ev {
        Event::Submitted(Submission { text, .. }) => transcript.push(Item::User(text)),
        Event::Error { message } => transcript.push(Item::Notice(theme::RED, format!("✗ {message}"))),
        Event::Recovered { message } => transcript.push(Item::Notice(theme::YELLOW, message)),
        Event::WakeReceived(w) => {
            let summary = clean(&w.summary);
            let detail = if summary.is_empty() { String::new() } else { format!(" · {summary}") };
            transcript
                .push(Item::Notice(theme::CYAN, format!("⚡ wake {} ({}){detail}", clean(&w.source), clean(&w.kind))));
        }
        Event::Route { groups, skills, source, ms, note } => {
            if !skills.is_empty() || !groups.is_empty() {
                let mut parts = vec![];
                if !groups.is_empty() {
                    parts.push(format!("tools +{}", groups.join(" +")));
                }
                if !skills.is_empty() {
                    parts.push(format!("skills {}", skills.join(", ")));
                }
                transcript.push(Item::Notice(theme::FAINT, format!("↳ {} · {source} {ms}ms", parts.join(" · "))));
            }
            if !note.is_empty() && note.contains("failed") {
                transcript.push(Item::Notice(theme::YELLOW, note));
            }
        }
        Event::Model(m) => {
            transcript.push(Item::Notice(
                theme::CYAN,
                format!("model → {} · {} ctx", m.model, construct_core::models::short_tokens(m.context_window as u64)),
            ));
        }
        Event::TurnEnd { steps, ms, interrupted, .. } => {
            transcript.on_event(&ev, catalog, &mut no_motion);
            let secs = ms as f32 / 1000.0;
            if interrupted {
                transcript.push(Item::Notice(theme::YELLOW, format!("■ interrupted after {secs:.1}s")));
            } else if steps > 1 {
                transcript.push(Item::Notice(theme::FAINT, format!("· {steps} steps · {secs:.1}s")));
            }
        }
        other => {
            transcript.on_event(&other, catalog, &mut no_motion);
        }
    }
}

/// Strip control characters (except `\n`) from every remote string field.
fn sanitize(mut ev: Event) -> Event {
    match &mut ev {
        Event::Submitted(s) => s.text = clean(&s.text),
        Event::Text { text } | Event::Reasoning { text } => *text = clean(text),
        Event::ToolPending { name } => *name = clean(name),
        Event::ToolStart { id, name, args } => {
            *id = clean(id);
            *name = clean(name);
            *args = clean(args);
        }
        Event::ToolOutput { id, text } => {
            *id = clean(id);
            *text = clean(text);
        }
        Event::ToolEnd { id, name, output, code, .. } => {
            *id = clean(id);
            *name = clean(name);
            *output = clean(output);
            *code = code.as_deref().map(clean);
        }
        Event::ChildToolStart(c) => {
            c.parent = clean(&c.parent);
            c.id = clean(&c.id);
            c.name = clean(&c.name);
            c.args = clean(&c.args);
        }
        Event::ChildTool(c) => {
            c.parent = clean(&c.parent);
            c.id = clean(&c.id);
            c.name = clean(&c.name);
            c.args = clean(&c.args);
            c.code = c.code.as_deref().map(clean);
        }
        Event::Error { message } | Event::Recovered { message } => *message = clean(message),
        Event::Model(m) => m.model = clean(&m.model),
        Event::Route { groups, skills, source, note, .. } => {
            for g in groups {
                *g = clean(g);
            }
            for s in skills {
                *s = clean(s);
            }
            *source = clean(source);
            *note = clean(note);
        }
        Event::Compacted { mode, .. } => *mode = clean(mode),
        Event::JobStart(j) => {
            j.id = clean(&j.id);
            j.label = clean(&j.label);
        }
        Event::JobEnd(j) => j.id = clean(&j.id),
        _ => {}
    }
    ev
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_events_are_cleaned_before_reaching_the_transcript() {
        let mut t = Transcript::default();
        let mut totals = Totals::default();
        apply(&mut t, &mut totals, Event::Text { text: "ok\x1b[2J\rhi".into() }, None);
        let mut m = Motion::default();
        let (lines, _, _) = t.frame(60, 10, 0.0, &mut m, None);
        let joined: String = lines.iter().flat_map(|l| l.spans.iter().map(|s| s.content.as_ref())).collect();
        assert!(joined.contains("\\u{1b}[2J"), "{joined}");
        assert!(!joined.contains('\x1b'));
    }
}
