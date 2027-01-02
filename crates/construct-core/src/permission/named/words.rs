//! Shell word splitting and secret-glob expansion for `permission::named`.
//! Kept separate from path classification so `named.rs` stays focused on
//! turning found paths into sandbox buckets and model-facing notes.

use crate::sandbox::Policy;
use std::path::{Path, PathBuf};

/// One word of a command, as the shell would hand it over.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Word {
    pub(super) text: String,
    /// Written in single quotes, so `~` and `$HOME` in it are not expanded.
    pub(super) literal: bool,
    /// Text the command carries rather than a place it opens: a heredoc's
    /// body, a comment, arithmetic, the pattern given to `grep`. A `/` there
    /// is a division sign or a string, so it names nothing outside the
    /// sandbox; secret files are still looked for (ADR 0111).
    pub(super) data: bool,
    /// Where the shell looks for a program to run.
    program: bool,
}

/// Programs that run the heredoc they are given as commands.
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ksh"];

/// Programs whose first argument is a pattern or a script, not a file, with
/// the flags that take the next word as their value.
const PATTERN_FIRST: &[(&str, &[&str])] = &[
    ("grep", GREP_VALUES),
    ("egrep", GREP_VALUES),
    ("fgrep", GREP_VALUES),
    ("rg", &["-A", "-B", "-C", "-m", "-g", "--glob", "-t", "-T", "--type"]),
    ("sed", &["-l"]),
    ("awk", &["-F", "-v"]),
    ("gawk", &["-F", "-v"]),
];
const GREP_VALUES: &[&str] = &["-A", "-B", "-C", "-m", "-d", "-D"];

/// The command's words, quotes removed, split where the shell would split
/// them (whitespace, `;`, `|`, `&`, redirections, parentheses, backticks).
pub(super) fn words(command: &str) -> Vec<Word> {
    let mut out = vec![];
    split(command, false, &mut out);
    mark_patterns(&mut out);
    out
}

/// The word being read, and where finished ones go.
struct Reader<'a> {
    out: &'a mut Vec<Word>,
    cur: Word,
    started: bool,
    data: bool,
    /// The next word is a program's name.
    program: bool,
}

impl Reader<'_> {
    fn push(&mut self, c: char) {
        self.started = true;
        self.cur.text.push(c);
    }
    fn flush(&mut self) {
        let w = std::mem::take(&mut self.cur);
        if std::mem::take(&mut self.started) {
            // `LC_ALL=C grep`: the program is still to come.
            let assigns = w.text.split_once('=').is_some_and(|(k, _)| !k.is_empty() && k.chars().all(is_name));
            self.out.push(Word { data: self.data, program: self.program && !assigns, ..w });
            self.program &= assigns;
        }
    }
    /// `;`, `|`, a newline: whatever follows is a new command.
    fn end_command(&mut self) {
        self.flush();
        self.program = true;
    }
}

fn split(text: &str, data: bool, out: &mut Vec<Word>) {
    let mut chars = text.chars().peekable();
    let mut heredocs: Vec<(String, bool)> = vec![];
    let mut line = out.len();
    let mut r = Reader { out, cur: Word::default(), started: false, data, program: true };
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                r.started = true;
                r.cur.literal = true;
                r.cur.text.extend(chars.by_ref().take_while(|&c| c != '\''));
            }
            '"' => {
                r.started = true;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => r.cur.text.extend(chars.next()),
                        c => r.cur.text.push(c),
                    }
                }
            }
            // A line carried on; anything else is taken as written.
            '\\' if chars.next_if_eq(&'\n').is_some() => {}
            '\\' => {
                r.started = true;
                r.cur.text.extend(chars.next());
            }
            '#' if !data && !r.started => {
                let mut comment = String::new();
                while let Some(c) = chars.next_if(|&c| c != '\n') {
                    comment.push(c);
                }
                split(&comment, true, r.out);
            }
            // `$((a / b))`
            '(' if !data && r.cur.text.ends_with('$') && chars.next_if_eq(&'(').is_some() => {
                let mut sum = String::new();
                while !sum.ends_with("))") {
                    let Some(c) = chars.next() else { break };
                    sum.push(c);
                }
                split(&sum, true, r.out);
            }
            '<' if !data && chars.next_if_eq(&'<').is_some() => {
                r.flush();
                // `<<<` gives a word, not a body.
                if chars.next_if_eq(&'<').is_none() {
                    heredocs.push(delimiter(&mut chars));
                }
            }
            '\n' => {
                r.end_command();
                let shell = r.out.iter().skip(line).any(|w| !w.data && SHELLS.contains(&base(&w.text)));
                for (end, tabs) in heredocs.drain(..) {
                    split(&body(&mut chars, &end, tabs), !shell, r.out);
                }
                line = r.out.len();
            }
            c if c.is_whitespace() || "<>".contains(c) => r.flush(),
            c if ";|&()`".contains(c) => r.end_command(),
            c => r.push(c),
        }
    }
    r.flush();
}

type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

/// What ends a heredoc, and whether `<<-` strips the tabs before it.
fn delimiter(chars: &mut Chars) -> (String, bool) {
    let tabs = chars.next_if_eq(&'-').is_some();
    while chars.next_if(|c| matches!(c, ' ' | '\t')).is_some() {}
    let mut end = String::new();
    while let Some(c) = chars.next_if(|c| !c.is_whitespace() && !";|&<>()".contains(*c)) {
        if !matches!(c, '\'' | '"' | '\\') {
            end.push(c);
        }
    }
    (end, tabs)
}

/// The heredoc's lines up to `end`, or all that is left without one.
fn body(chars: &mut Chars, end: &str, tabs: bool) -> String {
    let mut body = String::new();
    while chars.peek().is_some() {
        let line: String = chars.by_ref().take_while(|&c| c != '\n').collect();
        if (if tabs { line.trim_start_matches('\t') } else { &line }) == end {
            break;
        }
        body.push_str(&line);
        body.push('\n');
    }
    body
}

/// Mark what `grep '/tmp' notes` looks for as data. A flag this doesn't know
/// takes a value leaves the pattern read as a path, as any other word is.
fn mark_patterns(words: &mut [Word]) {
    let mut values: Option<&[&str]> = None;
    let mut skip = false;
    for w in words.iter_mut().filter(|w| !w.data) {
        if w.program {
            values = PATTERN_FIRST.iter().find(|(p, _)| *p == base(&w.text)).map(|(_, v)| *v);
            skip = false;
            continue;
        }
        let Some(takes) = values else { continue };
        if std::mem::take(&mut skip) {
            continue;
        }
        let short = w.text.starts_with('-') && !w.text.starts_with("--");
        if w.text == "--file" || (short && w.text.ends_with('f')) {
            // The patterns are in a file, so every other word is one too.
            values = None;
        } else if takes.contains(&w.text.as_str()) {
            skip = true;
        } else if !w.text.starts_with('-') {
            w.data = true;
            values = None;
        }
    }
}

/// Whether `command` throws its errors away or sends them down a pipe, so a
/// denial may leave nothing in its output. One that doesn't, and succeeds
/// with no denial showing, was not blocked.
pub fn hides_errors(command: &str) -> bool {
    command.contains("&>")
        || command.contains("|&")
        || command.split("2>").skip(1).any(|rest| match rest.strip_prefix("&1") {
            Some(rest) => rest.trim_start().starts_with('|') && !rest.trim_start().starts_with("||"),
            None => true,
        })
}

fn base(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

fn is_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Expand a shell glob like `.env*` or `*.pem` against its directory to catch
/// secret files before spawning. Skips bare `*` (e.g. `ls *`) and follows
/// bash's dotfile rule: a glob must start with `.` to match dotfiles.
pub(super) fn secret_glob_hits(policy: &Policy, value: &str, cwd: &Path) -> Vec<PathBuf> {
    if policy.off || value == "*" || value == "./*" || value.ends_with("/*") {
        return vec![];
    }
    let path = Path::new(value);
    let Some(pat) = path.file_name().and_then(|s| s.to_str()) else { return vec![] };
    let Ok(glob) = globset::GlobBuilder::new(pat).literal_separator(true).build() else { return vec![] };
    let matcher = glob.compile_matcher();
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => {
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                cwd.join(p)
            }
        }
        _ => cwd.to_path_buf(),
    };
    let Ok(entries) = std::fs::read_dir(&dir) else { return vec![] };
    let match_dot = pat.starts_with('.');
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else { return false };
            (!name.starts_with('.') || match_dot) && matcher.is_match(name) && policy.is_secret_denied(p)
        })
        .collect()
}
