//! Paste routing: modals own pasted text so a password never lands in the
//! composer or a peer transcript.

use super::App;

impl App {
    pub(crate) fn paste(&mut self, s: &str) {
        let s = s.replace("\r\n", "\n").replace('\r', "\n");
        if let Some(f) = self.files.as_mut() {
            f.paste(&s);
        } else if let Some(p) = self.browser.as_mut() {
            p.paste(&s);
        } else if !self.prompts.is_empty() {
            // The prompt queue captures every key (input.rs), so a paste must
            // not fall through to the composer: a pasted sudo password would
            // otherwise sit in plain text in the input line, sendable to the
            // model (#519). The queue itself decides what a paste means.
            self.prompts.paste(&s);
        } else if let Some(setup) = self.setup.as_mut() {
            // The setup box takes every key while open (input.rs), so it takes
            // the paste too: a pasted server url must not land in the hidden
            // composer behind it.
            setup.paste(&s);
        } else if self.peers.paste(&s) {
            // The peer popup owns the paste: a peer sudo dialog takes a
            // password, any other popup ignores it, and nothing leaks to the composer.
        } else if let Some(ins) = self.inspector.as_mut() {
            ins.paste(&s);
        } else {
            self.composer.paste(&s);
        }
    }
}
