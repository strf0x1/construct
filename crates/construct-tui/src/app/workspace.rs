//! The workspace context row above the status line: the directory this
//! session runs in and the git branch checked out there.
//!
//! The branch is read from `.git/HEAD` (following a worktree's `.git` file),
//! never by spawning git on the draw path, so the first frame stays fast.
//! It is re-read at most once a second when a frame is drawn.

use super::App;
use crate::theme;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// How often a drawn frame re-reads `.git/HEAD`.
const REFRESH: Duration = Duration::from_secs(1);
/// Keep at least this much room for the directory before a branch name.
const MIN_CWD: usize = 8;

/// The branch checked out under `cwd`, `@<short oid>` when detached, or
/// `None` outside a repository. Follows `.git` files for linked worktrees.
pub(super) fn read_branch(cwd: &Path) -> Option<String> {
    let dir = git_dir(cwd)?;
    let head = std::fs::read_to_string(dir.join("HEAD")).ok()?;
    parse_head(head.trim())
}

fn git_dir(cwd: &Path) -> Option<PathBuf> {
    for dir in cwd.ancestors() {
        let g = dir.join(".git");
        if g.is_dir() {
            return Some(g);
        }
        if g.is_file() {
            let text = std::fs::read_to_string(&g).ok()?;
            let line = text.lines().next()?.strip_prefix("gitdir:")?.trim();
            let p = PathBuf::from(line);
            return Some(if p.is_absolute() { p } else { dir.join(p) });
        }
    }
    None
}

fn parse_head(head: &str) -> Option<String> {
    if let Some(reference) = head.strip_prefix("ref:") {
        let r = reference.trim();
        return Some(r.strip_prefix("refs/heads/").unwrap_or(r).to_string());
    }
    let short = head.get(..7).filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))?;
    Some(format!("@{short}"))
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// `cwd` with `$HOME` as `~` and as much of the tail as fits in `max_width`.
fn display_cwd(cwd: &Path, home: Option<&Path>, max_width: usize) -> String {
    if cwd.as_os_str().is_empty() {
        return "?".into();
    }
    let raw = match home.and_then(|h| cwd.strip_prefix(h).ok()) {
        Some(rel) if rel.as_os_str().is_empty() => "~".to_string(),
        Some(rel) => format!("~/{}", rel.to_string_lossy().replace('\\', "/")),
        None => cwd.to_string_lossy().replace('\\', "/"),
    };
    fit_path(&raw, max_width)
}

fn fit_path(raw: &str, max: usize) -> String {
    if raw.width() <= max {
        return raw.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let (home, rest) = raw.strip_prefix("~/").map_or((false, raw), |r| (true, r));
    let parts: Vec<&str> = rest.split('/').filter(|p| !p.is_empty()).collect();
    let mut best = String::new();
    for k in 1..=parts.len() {
        let tail = parts.get(parts.len().saturating_sub(k)..).map(|p| p.join("/")).unwrap_or_default();
        let cand = format!("…/{tail}");
        if cand.width() <= max {
            best = cand;
        }
        if home {
            let with_home = format!("~/…/{tail}");
            if with_home.width() <= max {
                best = with_home;
            }
        }
    }
    if !best.is_empty() {
        return best;
    }
    tail_fit(raw, max)
}

/// Keep the last `max - 1` columns of `s`, marked with a leading ellipsis.
fn tail_fit(s: &str, max: usize) -> String {
    if s.width() <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    if max == 1 {
        return "…".into();
    }
    let mut out: Vec<char> = Vec::new();
    let mut w = 0usize;
    for c in s.chars().rev() {
        let cw = UnicodeWidthChar::width(c).unwrap_or(0);
        if w + cw + 1 > max {
            break;
        }
        out.push(c);
        w += cw;
    }
    out.reverse();
    format!("…{}", out.into_iter().collect::<String>())
}

impl App {
    pub(super) fn refresh_branch(&mut self) {
        if self.branch_at.elapsed() < REFRESH {
            return;
        }
        self.branch_at = Instant::now();
        self.branch = read_branch(&self.cwd);
    }

    /// One row: `▸ <cwd>  ⎇ <branch>`, compacted to `width`. No branch row
    /// outside a git repository.
    pub(super) fn workspace_line(&self, width: usize) -> Line<'static> {
        let width = width.max(1);
        let branch = self.branch.as_deref().filter(|b| !b.is_empty());
        let branch_name = branch.and_then(|b| {
            let room = width.saturating_sub(2 + MIN_CWD + 4);
            if room == 0 {
                return None;
            }
            if b.width() <= room { Some(b.to_string()) } else { Some(crate::text::fit(b, room)) }
        });
        let branch_w = branch_name.as_ref().map_or(0, |b| 4 + b.width());
        let cwd_room = width.saturating_sub(2 + branch_w).max(1);
        let cwd = display_cwd(&self.cwd, home_dir().as_deref(), cwd_room);
        let mut spans =
            vec![Span::styled("▸ ", Style::new().fg(theme::ACCENT2)), Span::styled(cwd, Style::new().fg(theme::SOFT))];
        if let Some(b) = branch_name {
            spans.push(Span::raw("  "));
            spans.push(Span::styled("⎇ ", theme::faint()));
            spans.push(Span::styled(b, Style::new().fg(theme::CYAN)));
        }
        Line::from(spans)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_refs_and_detached_oids_read_as_branch_labels() {
        assert_eq!(parse_head("ref: refs/heads/main").as_deref(), Some("main"));
        assert_eq!(parse_head("ref: refs/heads/feat/ergonomics").as_deref(), Some("feat/ergonomics"));
        assert_eq!(parse_head("0123456789abcdef0123456789abcdef01234567").as_deref(), Some("@0123456"));
        assert_eq!(parse_head("not a head"), None);
    }

    #[test]
    fn a_worktree_gitdir_file_leads_to_its_head() {
        let root = std::env::temp_dir().join(format!("construct-ws-{}", std::process::id()));
        let gitdir = root.join("git/worktrees/wt");
        let work = root.join("work");
        std::fs::create_dir_all(&gitdir).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(gitdir.join("HEAD"), "ref: refs/heads/topic\n").unwrap();
        std::fs::write(work.join(".git"), "gitdir: ../git/worktrees/wt\n").unwrap();
        std::fs::create_dir_all(work.join("sub")).unwrap();
        assert_eq!(read_branch(&work.join("sub")).as_deref(), Some("topic"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn cwd_hides_home_and_keeps_the_tail_when_it_must_shrink() {
        let home = Path::new("/home/alice");
        assert_eq!(display_cwd(Path::new("/home/alice"), Some(home), 40), "~");
        assert_eq!(display_cwd(Path::new("/home/alice/git/construct"), Some(home), 40), "~/git/construct");
        assert_eq!(display_cwd(Path::new("/home/alice/git/construct"), Some(home), 13), "~/…/construct");
        assert_eq!(display_cwd(Path::new("/home/alice/git/construct"), Some(home), 12), "…/construct");
        assert_eq!(display_cwd(Path::new("/tmp/some-very-long-name"), None, 10), "…long-name");
        assert_eq!(display_cwd(Path::new("/"), None, 10), "/");
        assert_eq!(display_cwd(Path::new("/a/b/c"), None, 0), "");
    }
}
