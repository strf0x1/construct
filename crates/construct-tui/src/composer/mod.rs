//! The input line editor, prompt history and slash palette. Owns the cursor
//! invariant (always on a UTF-8 char boundary of `input`) so callers never
//! reach into string offsets or palette state directly.

mod blocks;
mod line;
mod palette;

use crate::pastes::Attachment;
use construct_core::config::Config;
use construct_core::skills::Skill;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use palette::{Kind, Palette, Query};
use ratatui::text::Line;

/// One submitted draft: what the transcript shows (chips intact) and what
/// the model receives (chips expanded).
pub(crate) struct Submitted {
    pub display: String,
    pub text: String,
    pub images: Vec<(String, Vec<u8>)>,
}

#[derive(Default, Clone)]
struct History {
    display: String,
    attachments: Vec<Attachment>,
}

#[derive(Default)]
pub(crate) struct Composer {
    input: String,
    cursor: usize,
    history: Vec<History>,
    hist_pos: Option<usize>,
    /// Pasted blocks and clipboard images hidden behind `#N` chips in the input.
    attachments: Vec<Attachment>,
    /// Last attachment id handed out; never reused, so every chip in a
    /// session has one meaning.
    next_attach: usize,
    /// The slash palette, while the input is a lone `/word` or `/model <word>`.
    palette: Option<Palette>,
    /// The input esc closed the palette on; it stays closed until that changes.
    palette_off: Option<String>,
    /// The first wrapped input row shown in the composer viewport (#551).
    view_top: usize,
    /// True after the wheel scrolled the input view away from the cursor; an
    /// edit clears it so the viewport follows the cursor again.
    view_pinned: bool,
    /// The wrapped-row count and viewport height from the last layout, for
    /// wheel scrolling.
    view_total: usize,
    view_height: usize,
}

impl Composer {
    pub(crate) fn is_empty(&self) -> bool {
        self.input.is_empty()
    }

    pub(crate) fn clear(&mut self) {
        self.input.clear();
        self.cursor = 0;
        self.attachments.clear();
        self.follow_input();
        self.view_top = 0;
    }

    pub(crate) fn insert(&mut self, s: &str) {
        self.input.insert_str(self.cursor, s);
        self.cursor += s.len();
        self.follow_input();
    }

    /// Open, narrow or close the palette to match the input. The skill library
    /// is read only when the query changes.
    pub(crate) fn refresh_palette(
        &mut self,
        cfg: &Config,
        skills: impl FnOnce() -> Vec<Skill>,
        peers: &[(String, String)],
    ) {
        let query = match palette::query(&self.input) {
            Some(q) if self.palette_off.as_deref() != Some(self.input.as_str()) => q,
            _ => {
                self.palette = None;
                return;
            }
        };
        let (q, kind) = match query {
            Query::Command(q) => (q.to_string(), Kind::Command),
            Query::Model(q) => (q.to_string(), Kind::Model),
            Query::Peer(q) => (q.to_string(), Kind::Peer),
        };
        if self.palette.as_ref().is_some_and(|p| p.matches(&q, kind)) {
            return;
        }
        let items = match kind {
            Kind::Model => palette::model_candidates(&q, cfg),
            Kind::Peer => palette::peer_candidates(&q, peers),
            Kind::Command => palette::candidates(&q, &skills()),
        };
        self.palette = (!items.is_empty()).then_some(Palette::new(q, kind, items));
    }

    /// Drop any cached palette (for example after a turn that may have written a
    /// skill); returns true if a palette was open so the caller can rebuild it.
    pub(crate) fn invalidate_palette(&mut self) -> bool {
        self.palette.take().is_some()
    }

    pub(crate) fn palette_lines(&self, width: usize, rows: usize) -> Vec<Line<'static>> {
        self.palette.as_ref().map(|p| p.lines(width, rows)).unwrap_or_default()
    }

    /// A key while the slash palette is open. Up and down move the selection,
    /// tab completes it, esc closes the palette. Enter completes a skill, a
    /// model or a command that needs an argument, and otherwise lets the
    /// command run; a model already completed is run by the next enter.
    /// Returns true when the key was used up here.
    pub(crate) fn palette_key(&mut self, k: KeyEvent) -> bool {
        let Some(p) = self.palette.as_mut() else { return false };
        let plain = !k.modifiers.intersects(KeyModifiers::ALT | KeyModifiers::SHIFT | KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Up => p.step(false),
            KeyCode::Down => p.step(true),
            KeyCode::Esc => {
                self.palette_off = Some(self.input.clone());
                self.palette = None;
            }
            KeyCode::Tab | KeyCode::Enter if plain || k.code == KeyCode::Tab => {
                let Some(item) = p.selected() else { return false };
                let text = item.completion();
                let is_arg = item.is_arg();
                let done = is_arg && self.input == text;
                // Enter on a plain command, or on an arg that is already typed
                // out, falls through and sends it.
                let run = k.code == KeyCode::Enter && (!item.takes_input() || done);
                self.input = text;
                self.cursor = self.input.len();
                self.follow_input();
                if is_arg {
                    // Complete means done narrowing: close until the input changes.
                    self.palette_off = Some(self.input.clone());
                    self.palette = None;
                }
                return !run;
            }
            _ => return false,
        }
        true
    }

    /// Apply a line-editing key; returns the submission when Enter sends text.
    pub(crate) fn edit_key(&mut self, k: KeyEvent) -> Option<Submitted> {
        self.follow_input();
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        match k.code {
            KeyCode::Enter if alt || shift => self.insert("\n"),
            KeyCode::Char('j') if ctrl => self.insert("\n"),
            KeyCode::Enter => {
                // A trailing backslash continues the line, like a shell.
                if self.input.ends_with('\\') && self.cursor == self.input.len() {
                    self.input.pop();
                    self.cursor -= 1;
                    self.insert("\n");
                    return None;
                }
                return self.submit();
            }
            KeyCode::Backspace if ctrl || alt => self.delete_word(),
            KeyCode::Char('w') if ctrl => self.delete_word(),
            KeyCode::Backspace => {
                if let Some(t) = self.token_before_cursor() {
                    self.input.replace_range(t.start..self.cursor, "");
                    self.cursor = t.start;
                } else if self.cursor > 0 {
                    let p = self.prev_boundary();
                    self.input.replace_range(p..self.cursor, "");
                    self.cursor = p;
                }
            }
            KeyCode::Delete => {
                if let Some(t) = self.token_after_cursor() {
                    self.input.replace_range(t.start..t.end, "");
                } else if self.cursor < self.input.len() {
                    let n = self.next_boundary();
                    self.input.replace_range(self.cursor..n, "");
                }
            }
            KeyCode::Left => {
                self.cursor = self.token_before_cursor().map_or_else(|| self.prev_boundary(), |t| t.start);
            }
            KeyCode::Right => {
                self.cursor = self.token_after_cursor().map_or_else(|| self.next_boundary(), |t| t.end);
            }
            KeyCode::Home => self.cursor = self.before_cursor().rfind('\n').map(|i| i + 1).unwrap_or(0),
            KeyCode::End => {
                self.cursor = self.after_cursor().find('\n').map(|i| self.cursor + i).unwrap_or(self.input.len());
            }
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::Char('e') if ctrl => self.cursor = self.input.len(),
            KeyCode::Char('u') if ctrl => {
                self.input.replace_range(..self.cursor, "");
                self.cursor = 0;
            }
            KeyCode::Char('k') if ctrl => self.input.truncate(self.cursor),
            KeyCode::Char('p') if ctrl && !self.input.contains('\n') => {
                if self.history.is_empty() {
                    return None;
                }
                let i = match self.hist_pos {
                    Some(0) => 0,
                    Some(i) => i - 1,
                    None => self.history.len() - 1,
                };
                self.recall(Some(i));
            }
            KeyCode::Char('n') if ctrl && !self.input.contains('\n') => {
                if let Some(i) = self.hist_pos {
                    if i + 1 < self.history.len() {
                        self.recall(Some(i + 1));
                    } else {
                        self.recall(None);
                    }
                }
            }
            KeyCode::Char(c) if !ctrl => {
                let mut b = [0u8; 4];
                self.insert(c.encode_utf8(&mut b));
            }
            KeyCode::Tab => self.insert("    "),
            _ => {}
        }
        self.prune_attachments();
        None
    }

    #[expect(clippy::string_slice, reason = "the cursor only ever moves to a char boundary")]
    fn before_cursor(&self) -> &str {
        &self.input[..self.cursor]
    }

    #[expect(clippy::string_slice, reason = "the cursor only ever moves to a char boundary")]
    fn after_cursor(&self) -> &str {
        &self.input[self.cursor..]
    }

    fn prev_boundary(&self) -> usize {
        self.before_cursor().char_indices().last().map(|(i, _)| i).unwrap_or(0)
    }

    fn next_boundary(&self) -> usize {
        self.after_cursor().char_indices().nth(1).map(|(i, _)| self.cursor + i).unwrap_or(self.input.len())
    }

    fn delete_word(&mut self) {
        let start = word_start(self.before_cursor());
        self.input.replace_range(start..self.cursor, "");
        self.cursor = start;
    }
}

/// Where the last word of `before` starts: just past the space before it,
/// which may be wider than a byte (U+3000).
fn word_start(before: &str) -> usize {
    let trimmed = before.trim_end();
    trimmed.char_indices().rfind(|(_, c)| c.is_whitespace()).map_or(0, |(i, c)| i + c.len_utf8())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::prop;
    use proptest::prelude::*;

    /// One user action: a key, or a bracketed paste.
    #[derive(Debug, Clone)]
    enum Act {
        Key(KeyCode, KeyModifiers),
        Paste(String),
    }

    fn act() -> impl Strategy<Value = Act> {
        let (none, ctrl, alt) = (KeyModifiers::NONE, KeyModifiers::CONTROL, KeyModifiers::ALT);
        let keys = [
            (KeyCode::Backspace, none),
            (KeyCode::Backspace, ctrl),
            (KeyCode::Delete, none),
            (KeyCode::Left, none),
            (KeyCode::Right, none),
            (KeyCode::Home, none),
            (KeyCode::End, none),
            (KeyCode::Enter, none),
            (KeyCode::Enter, alt),
            (KeyCode::Tab, none),
            (KeyCode::Char('a'), ctrl),
            (KeyCode::Char('e'), ctrl),
            (KeyCode::Char('u'), ctrl),
            (KeyCode::Char('k'), ctrl),
            (KeyCode::Char('w'), ctrl),
            (KeyCode::Char('j'), ctrl),
            (KeyCode::Char('p'), ctrl),
            (KeyCode::Char('n'), ctrl),
        ];
        prop_oneof![
            4 => proptest::sample::select(keys.to_vec()).prop_map(|(k, m)| Act::Key(k, m)),
            4 => any::<char>().prop_map(|c| Act::Key(KeyCode::Char(if c == '/' || c.is_control() { 'x' } else { c }), KeyModifiers::NONE)),
            1 => prop::text().prop_map(|t| Act::Paste(t.replace('/', ""))),
        ]
    }

    #[test]
    fn the_cursor_follows_a_pasted_tab_as_drawn() {
        // Shrunk from `editing_keeps_the_cursor_on_a_char_boundary` (a `\0`):
        // a tab draws as nothing, so the cursor sits right after the `x`.
        let mut c = Composer::default();
        c.insert("\tx");
        assert_eq!(c.lines(40, false, None).1, (0, 3));
    }

    fn line_text(lines: &[Line<'_>]) -> String {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_large_paste_becomes_a_chip_and_expands_on_submit() {
        let mut c = Composer::default();
        let body = "pasted body ".repeat(50);
        c.insert("before ");
        c.paste(&body);
        c.insert(" after");
        assert_eq!(c.attachments.len(), 1);
        let (lines, cursor) = c.lines(80, false, None);
        let shown = line_text(&lines);
        assert!(shown.contains("▌ #1 pasted text"), "{shown}");
        assert!(shown.contains("#1 after"), "{shown}");
        assert!(!shown.contains("pasted body"), "the body should be behind the chip: {shown}");
        assert_eq!(cursor.1, 2 + "before #1 after".len() as u16);
        let sub = c.edit_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)).unwrap();
        assert_eq!(sub.display, format!("before {} after", crate::pastes::token(1)));
        assert_eq!(sub.text, format!("before [Attachment #1: pasted text]\n{body}\n[/Attachment #1] after"));
        assert!(sub.images.is_empty());
        assert_eq!(c.attachments.len(), 0, "the sent draft leaves no attached block behind");
    }

    #[test]
    fn a_paste_chip_moves_and_deletes_as_one_unit() {
        let mut c = Composer::default();
        let body = "x".repeat(450);
        c.insert("a ");
        c.paste(&body);
        let start = 2;
        let end = c.cursor;
        c.insert("z");
        c.edit_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        c.edit_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(c.cursor, start, "left skips the whole chip");
        c.edit_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(c.cursor, end, "right skips the whole chip");
        c.edit_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(c.cursor, end + 1);
        c.edit_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        assert_eq!(c.cursor, end);
        assert_eq!(c.attachments.len(), 1, "deleting the typed z leaves the chip");
        c.edit_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        assert_eq!(c.input, "a ");
        assert!(c.attachments.is_empty(), "backspace deletes the whole chip");
        let (lines, _) = c.lines(80, false, None);
        assert!(!line_text(&lines).contains("pasted text"), "the attachment indicator disappears with the chip");
    }

    #[test]
    fn small_pastes_stay_plain_text_and_history_keeps_chips() {
        let mut c = Composer::default();
        c.paste("a small paste");
        assert_eq!(c.input, "a small paste");
        assert!(c.attachments.is_empty());
        c.clear();
        let body = "history body ".repeat(40);
        c.paste(&body);
        let first = c.edit_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)).unwrap();
        assert!(first.text.starts_with("[Attachment #1: pasted text]\n"));
        assert!(first.text.contains(&body));
        c.paste(&body);
        let second = c.edit_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)).unwrap();
        assert_eq!(second.display, crate::pastes::token(2));
        c.edit_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL));
        c.edit_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL));
        assert_eq!(c.attachments.len(), 1, "recalled history restores the chip");
        let recalled = c.edit_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)).unwrap();
        assert_eq!(recalled.display, crate::pastes::token(1));
        assert!(recalled.text.contains(&body));
    }

    #[test]
    fn pasted_images_are_numbered_with_text_blocks_in_prompt_order() {
        let mut c = Composer::default();
        let body = "image neighbor ".repeat(40);
        c.insert("look ");
        c.attach_image("image/png".into(), vec![1, 2, 3]);
        c.insert(" and ");
        c.paste(&body);
        let (lines, _) = c.lines(80, false, None);
        let shown = line_text(&lines);
        assert!(shown.contains("▌ #1 image · PNG · 3 B"), "{shown}");
        assert!(shown.contains("▌ #2 pasted text"), "{shown}");
        assert!(shown.contains("look #1 and #2"), "{shown}");
        let sub = c.edit_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)).unwrap();
        assert_eq!(sub.display, format!("look {} and {}", crate::pastes::token(1), crate::pastes::token(2)));
        assert!(sub.text.starts_with("look [Attachment #1: image] and [Attachment #2: pasted text]\n"));
        assert!(sub.text.contains(&body));
        assert_eq!(sub.images, vec![("image/png".to_string(), vec![1, 2, 3])]);
        assert!(c.attachments.is_empty());
    }

    #[test]
    fn the_input_viewport_follows_the_cursor_and_the_wheel_pins_it() {
        let mut c = Composer::default();
        assert_eq!(c.view_top(20, 19, 3), 17);
        assert!(c.scroll_view(-10));
        assert_eq!(c.view_top(20, 19, 3), 7);
        assert!(c.scroll_view(100));
        assert_eq!(c.view_top(20, 19, 3), 17);
        assert!(c.scroll_view(-100));
        assert_eq!(c.view_top(20, 19, 3), 0);
        c.insert("x");
        assert_eq!(c.view_top(20, 19, 3), 17, "an edit follows the cursor again");
        assert_eq!(c.view_top(2, 1, 3), 0);
        assert!(!c.scroll_view(-1), "nothing to scroll when every row fits");
    }

    #[test]
    fn restoring_history_keeps_a_kept_drafts_view() {
        let mut c = Composer::default();
        c.insert("one\ntwo\nthree\nfour\nfive");
        assert_eq!(c.view_top(5, 4, 2), 3);
        assert!(c.scroll_view(-2));
        assert_eq!(c.view_top(5, 4, 2), 1);
        c.replace_history(vec!["older".into()], true);
        assert_eq!(c.view_top(5, 4, 2), 1, "a preserved draft keeps its scrolled view");
        c.replace_history(vec![], false);
        assert_eq!(c.view_top(1, 0, 2), 0, "a cleared draft starts at the top");
    }

    #[test]
    fn an_emoji_keycap_wraps_at_its_drawn_width() {
        // Shrunk from `editing_keeps_the_cursor_on_a_char_boundary`: `0` and
        // U+FE0F draw two columns wide, one more than the chars count.
        let mut c = Composer::default();
        c.insert(&format!("{}0\u{fe0f}", "x".repeat(27)));
        for l in c.lines(31, false, None).0 {
            assert!(prop::cols(&l) <= 30, "{l:?}");
        }
    }

    proptest! {
        #![proptest_config(prop::config())]

        /// Any run of edits leaves the cursor on a char boundary of the
        /// input, and the input box wraps every row inside its width.
        #[test]
        fn editing_keeps_the_cursor_on_a_char_boundary(
            acts in proptest::collection::vec(act(), 0..24),
            width in 0usize..60,
        ) {
            let mut c = Composer::default();
            for a in acts {
                match a {
                    Act::Key(k, m) => {
                        c.edit_key(KeyEvent::new(k, m));
                    }
                    Act::Paste(t) => c.paste(&t.replace("\r\n", "\n").replace('\r', "\n")),
                }
                prop_assert!(c.input.is_char_boundary(c.cursor), "cursor {} in {:?}", c.cursor, c.input);
            }
            let (lines, (_, col)) = c.lines(width, false, None);
            let room = 2 + width.saturating_sub(3).max(4);
            for l in &lines {
                prop_assert!(prop::cols(l) <= room, "{} > {room}: {l:?}", prop::cols(l));
            }
            prop_assert!(usize::from(col) <= room, "cursor column {col} > {room}");
        }
    }

    #[test]
    fn word_start_steps_over_a_wide_space() {
        assert_eq!(word_start("one two  "), 4);
        assert_eq!(word_start("word"), 0);
        assert_eq!(word_start("一\u{3000}二"), "一\u{3000}".len());
    }
}
