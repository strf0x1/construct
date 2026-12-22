//! The first-run setup box (#516): the local inference servers background
//! probing found, plus a line to type any other url. It reports the url to add
//! and lets `app` do the writing, so the box itself stays free of IO. It takes
//! every key while open, like the model picker.

mod draw;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// What a key did to the setup box.
#[derive(Debug, PartialEq)]
pub(crate) enum Outcome {
    Stay,
    Close,
    /// Add this url as a provider. `name` is the probed server's own name when
    /// one is known, `None` for a typed url (app derives a unique one).
    Add {
        url: String,
        name: Option<String>,
    },
}

/// One row of the box: a probed server, or the line that starts typing a url.
struct Entry {
    /// The url to add; `None` for the "type a url" row.
    url: Option<String>,
    /// The probed server's own name, when it has one.
    name: Option<String>,
    /// The headline: the server's name, or "type a url".
    label: String,
    /// The quiet second column: the url, or the model count.
    detail: String,
    /// True for the trailing "type a url" row.
    custom: bool,
}

pub(crate) struct Setup {
    entries: Vec<Entry>,
    selected: usize,
    /// True while a custom url is being typed.
    typing: bool,
    query: String,
    /// Probing is still running and nothing has been found yet.
    probing: bool,
}

impl Setup {
    /// Open the box over whatever probing has found so far. `probed` is
    /// `(name, url, model_count)` in display order; `probing` keeps the
    /// "looking for local servers" line up until the first result lands.
    pub(crate) fn open(probed: &[(String, String, usize)], probing: bool) -> Self {
        let mut s = Self { entries: vec![], selected: 0, typing: false, query: String::new(), probing };
        s.set_probed(probed);
        // `set_probed` stands for a result having landed and lowers the flag;
        // opening while the probe is still running raises it again so the
        // "looking for local servers" line shows until the first result.
        s.probing = probing;
        s
    }

    /// Replace the probed rows (probing landed after the box opened), keeping
    /// the typing state and the trailing row.
    pub(crate) fn set_probed(&mut self, probed: &[(String, String, usize)]) {
        let keep_selected_url = self.entries.get(self.selected).and_then(|e| e.url.clone());
        self.entries = probed
            .iter()
            .map(|(name, url, n)| Entry {
                url: Some(url.clone()),
                name: Some(name.clone()),
                label: name.clone(),
                detail: if *n == 1 { "1 model".to_string() } else { format!("{n} models") },
                custom: false,
            })
            .collect();
        self.entries.push(Entry {
            url: None,
            name: None,
            label: "type a url".into(),
            detail: String::new(),
            custom: true,
        });
        self.probing = false;
        // Keep the highlight on the same server if it is still there.
        self.selected = match keep_selected_url {
            Some(u) => self.entries.iter().position(|e| e.url.as_deref() == Some(u.as_str())).unwrap_or(0),
            None => 0,
        };
    }

    fn current(&self) -> Option<&Entry> {
        self.entries.get(self.selected)
    }

    fn step(&mut self, by: isize) {
        let n = self.entries.len();
        if n > 0 {
            self.selected = (self.selected as isize + by).rem_euclid(n as isize) as usize;
        }
    }

    /// A paste goes into the url line, starting it if it is not open yet: a
    /// url is what anyone pastes here. Line breaks and surrounding space are
    /// dropped, so a url copied with its newline does not add itself.
    pub(crate) fn paste(&mut self, s: &str) {
        let text: String = s.chars().filter(|c| !c.is_control()).collect();
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if !self.typing {
            self.typing = true;
            self.query.clear();
        }
        self.query.push_str(text);
    }

    pub(crate) fn key(&mut self, k: KeyEvent) -> Outcome {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if self.typing {
            match k.code {
                KeyCode::Esc => {
                    self.typing = false;
                    self.query.clear();
                }
                KeyCode::Enter => {
                    let url = self.query.trim().to_string();
                    if url.is_empty() {
                        return Outcome::Stay;
                    }
                    return Outcome::Add { url, name: None };
                }
                KeyCode::Backspace => {
                    self.query.pop();
                }
                KeyCode::Char(c) if !ctrl => self.query.push(c),
                _ => {}
            }
            return Outcome::Stay;
        }
        match k.code {
            KeyCode::Esc => return Outcome::Close,
            KeyCode::Char('c' | 'd') if ctrl => return Outcome::Close,
            KeyCode::Enter => {
                return match self.current() {
                    Some(e) if e.custom => {
                        self.typing = true;
                        self.query.clear();
                        Outcome::Stay
                    }
                    Some(e) => Outcome::Add { url: e.url.clone().unwrap_or_default(), name: e.name.clone() },
                    None => Outcome::Stay,
                };
            }
            KeyCode::Up => self.step(-1),
            KeyCode::Down => self.step(1),
            KeyCode::Char('p') if ctrl => self.step(-1),
            KeyCode::Char('n') if ctrl => self.step(1),
            // Any printable character jumps straight into typing a url.
            KeyCode::Char(c) if !ctrl => {
                self.typing = true;
                self.query.clear();
                self.query.push(c);
            }
            _ => {}
        }
        Outcome::Stay
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn probed() -> Vec<(String, String, usize)> {
        vec![("ollama".into(), "http://127.0.0.1:11434/v1".into(), 3)]
    }

    #[test]
    fn enter_on_a_probed_server_adds_it_by_its_own_name() {
        let mut s = Setup::open(&probed(), false);
        assert_eq!(
            s.key(key(KeyCode::Enter)),
            Outcome::Add { url: "http://127.0.0.1:11434/v1".into(), name: Some("ollama".into()) }
        );
    }

    #[test]
    fn the_trailing_row_starts_typing_and_enter_adds_the_typed_url() {
        let mut s = Setup::open(&probed(), false);
        s.key(key(KeyCode::Down)); // move to "type a url"
        assert_eq!(s.key(key(KeyCode::Enter)), Outcome::Stay);
        assert!(s.typing);
        for c in "http://10.0.0.5:8000/v1".chars() {
            s.key(key(KeyCode::Char(c)));
        }
        assert_eq!(s.key(key(KeyCode::Enter)), Outcome::Add { url: "http://10.0.0.5:8000/v1".into(), name: None });
    }

    #[test]
    fn a_paste_opens_the_url_line_and_enter_adds_it() {
        let mut s = Setup::open(&probed(), false);
        s.paste("http://192.168.1.5:8000/v1\n");
        assert!(s.typing);
        assert_eq!(s.key(key(KeyCode::Enter)), Outcome::Add { url: "http://192.168.1.5:8000/v1".into(), name: None });
        // Pasting while typing appends; whitespace alone changes nothing.
        let mut s = Setup::open(&[], false);
        s.key(key(KeyCode::Char('h')));
        s.paste("ttp://box:8080");
        s.paste(" \r\n");
        assert_eq!(s.query, "http://box:8080");
    }

    #[test]
    fn esc_in_typing_goes_back_and_esc_in_the_list_closes() {
        let mut s = Setup::open(&[], true);
        s.key(key(KeyCode::Char('h')));
        assert!(s.typing);
        assert_eq!(s.key(key(KeyCode::Esc)), Outcome::Stay);
        assert!(!s.typing);
        assert_eq!(s.key(key(KeyCode::Esc)), Outcome::Close);
    }

    #[test]
    fn late_results_keep_the_selection_on_the_same_server() {
        let mut s = Setup::open(&[], true);
        s.set_probed(&[
            ("ollama".into(), "http://127.0.0.1:11434/v1".into(), 1),
            ("vllm".into(), "http://127.0.0.1:8000/v1".into(), 2),
        ]);
        s.key(key(KeyCode::Down)); // vllm
        s.set_probed(&[
            ("vllm".into(), "http://127.0.0.1:8000/v1".into(), 2),
            ("ollama".into(), "http://127.0.0.1:11434/v1".into(), 1),
        ]);
        assert_eq!(s.current().unwrap().label, "vllm");
    }
}
