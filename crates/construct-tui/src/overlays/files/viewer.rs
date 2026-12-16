//! The read-only file viewer's state: bounded content, cached styled lines
//! (markdown through `markdown.rs`, code through the shared highlighter with
//! line numbers), and scroll bounds updated at draw time.

use super::list::FileEntry;
use super::read::{self, Content};
use crate::theme;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use std::path::{Path, PathBuf};

pub(crate) struct Viewer {
    pub(crate) path: PathBuf,
    pub(crate) display: String,
    content: Content,
    lines: Vec<Line<'static>>,
    rendered_width: usize,
    pub(crate) scroll: u16,
    pub(crate) max_scroll: u16,
}

impl Viewer {
    pub(crate) fn open(entry: FileEntry) -> Self {
        let content = read::read(&entry.path);
        Self {
            path: entry.path,
            display: entry.display,
            content,
            lines: Vec::new(),
            rendered_width: 0,
            scroll: 0,
            max_scroll: 0,
        }
    }

    pub(crate) fn reload(&mut self) {
        self.content = read::read(&self.path);
        self.lines.clear();
        self.rendered_width = 0;
        self.scroll = self.scroll.min(self.max_scroll);
    }

    pub(crate) fn note(&self) -> Option<String> {
        self.content.note()
    }

    pub(crate) fn scroll(&mut self, delta: i32) {
        let next = i32::from(self.scroll).saturating_add(delta).clamp(0, i32::from(self.max_scroll));
        self.scroll = next as u16;
    }

    pub(crate) fn top(&mut self) {
        self.scroll = 0;
    }

    pub(crate) fn bottom(&mut self) {
        self.scroll = self.max_scroll;
    }

    pub(crate) fn lines(&mut self, width: usize) -> &[Line<'static>] {
        if self.rendered_width != width {
            self.lines = build(&self.path, &self.content, width);
            self.rendered_width = width;
        }
        &self.lines
    }

    pub(crate) fn lines_slice(&self) -> &[Line<'static>] {
        &self.lines
    }

    pub(crate) fn prepare(&mut self, width: usize, height: u16) -> (u16, usize) {
        let _ = self.lines(width);
        self.max_scroll = self.lines.len().saturating_sub(height as usize).min(usize::from(u16::MAX)) as u16;
        self.scroll = self.scroll.min(self.max_scroll);
        (self.scroll, self.lines.len())
    }
}

fn is_markdown(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("md" | "markdown" | "mdx")
    )
}

fn build(path: &Path, content: &Content, width: usize) -> Vec<Line<'static>> {
    match content {
        Content::Unreadable(msg) => vec![Line::from(Span::styled(format!(" {msg}"), Style::new().fg(theme::YELLOW)))],
        Content::Binary { bytes, reason } => vec![Line::from(vec![
            Span::styled(" ⚠ ", Style::new().fg(theme::YELLOW)),
            Span::styled(format!("{reason} ({}) · not shown", read::size(*bytes)), Style::new().fg(theme::YELLOW)),
        ])],
        Content::Text { text, .. } => {
            if is_markdown(path) {
                crate::markdown::render(text, width.max(10))
            } else {
                code_lines(path, text, width.max(10))
            }
        }
    }
}

fn code_lines(path: &Path, text: &str, width: usize) -> Vec<Line<'static>> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return vec![Line::from(Span::styled(" (empty file)", theme::faint()))];
    }
    let digits = lines.len().to_string().len();
    let fills = theme::code_fills();
    let base = if fills { Style::new().bg(theme::CHIP_BG) } else { Style::new() };
    let gutter_style = if fills { base.fg(theme::FAINT) } else { theme::faint() };
    let lexer = crate::syntax::for_path(&path.to_string_lossy());
    let mut state = crate::syntax::State::default();
    let mut out = Vec::new();
    for (i, raw) in lines.iter().enumerate() {
        let expanded = raw.replace('\t', "    ");
        let mut spans = crate::syntax::line(lexer, &expanded, &mut state, base);
        if spans.is_empty() {
            spans.push(Span::styled(String::new(), base));
        }
        let indent = vec![Span::styled(format!(" {:>digits$} │ ", i + 1), gutter_style)];
        let hang = vec![Span::styled(format!(" {:>digits$}   ", ""), if fills { base } else { Style::default() })];
        let mut rows = crate::text::wrap(spans, width, indent, hang);
        for row in &mut rows {
            if fills {
                let used = row.width();
                if used < width {
                    row.spans.push(Span::styled(" ".repeat(width - used), base));
                }
            }
        }
        out.extend(rows);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlays::files::list::{FileEntry, Op};

    fn entry(name: &str, text: &str) -> (FileEntry, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("construct-viewer-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        (FileEntry { path: path.clone(), display: name.into(), op: Op::Edited }, dir)
    }

    fn plain(lines: &[Line]) -> String {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn markdown_uses_the_markdown_renderer_and_code_is_numbered() {
        let (md, dir) = entry("a.md", "# Title\n\n- item\n\n```rust\nlet x = 1;\n```\n");
        let mut v = Viewer::open(md);
        let lines: Vec<Line> = v.lines(60).to_vec();
        let text = plain(&lines);
        assert!(text.contains("Title") && !text.contains("# Title"), "{text}");
        assert!(text.contains("item"));
        let (rs, _) = entry("a.rs", "pub fn main() {\n    let x = 1;\n}\n");
        let mut v = Viewer::open(rs);
        let lines: Vec<Line> = v.lines(60).to_vec();
        let text = plain(&lines);
        assert!(text.contains("1 │ pub fn main()"), "{text}");
        assert!(text.contains("2 │     let x = 1;"), "{text}");
        assert!(text.contains("3 │ }"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn binary_and_missing_files_show_a_clear_state() {
        let dir = std::env::temp_dir().join(format!("construct-viewer-bin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("x.bin");
        std::fs::write(&path, b"ab\0cd").unwrap();
        let mut v = Viewer::open(FileEntry { path: path.clone(), display: "x.bin".into(), op: Op::Edited });
        let text = plain(v.lines(60));
        assert!(text.contains("binary file") && text.contains("not shown"), "{text}");
        let missing = dir.join("gone.txt");
        let mut v = Viewer::open(FileEntry { path: missing, display: "gone.txt".into(), op: Op::Edited });
        let text = plain(v.lines(60));
        assert!(text.contains("cannot read"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
