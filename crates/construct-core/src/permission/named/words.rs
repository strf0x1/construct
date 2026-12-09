//! Shell word splitting and secret-glob expansion for `permission::named`.
//! Kept separate from path classification so `named.rs` stays focused on
//! turning found paths into sandbox buckets and model-facing notes.

use crate::sandbox::Policy;
use std::path::{Path, PathBuf};

/// The command's words, quotes removed, split where the shell would split
/// them (whitespace, `;`, `|`, `&`, redirections, parentheses, backticks).
/// The flag says the word was written in single quotes, so `~` and `$HOME`
/// in it are not expanded.
pub(super) fn words(command: &str) -> Vec<(String, bool)> {
    let mut out = vec![];
    let (mut cur, mut literal, mut started) = (String::new(), false, false);
    let mut chars = command.chars();
    let mut flush = |cur: &mut String, literal: &mut bool, started: &mut bool| {
        if *started {
            out.push((std::mem::take(cur), *literal));
        }
        (*literal, *started) = (false, false);
    };
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                started = true;
                literal = true;
                cur.extend(chars.by_ref().take_while(|&c| c != '\''));
            }
            '"' => {
                started = true;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => cur.extend(chars.next()),
                        c => cur.push(c),
                    }
                }
            }
            '\\' => {
                started = true;
                cur.extend(chars.next());
            }
            c if c.is_whitespace() || ";|&()<>`".contains(c) => flush(&mut cur, &mut literal, &mut started),
            c => {
                started = true;
                cur.push(c);
            }
        }
    }
    flush(&mut cur, &mut literal, &mut started);
    out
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
