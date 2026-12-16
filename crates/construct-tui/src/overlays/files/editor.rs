//! Handing a file to the user's own editor (`ctrl-e` in the files overlay).
//! No editor is embedded and no crate is added: `$VISUAL` / `$EDITOR` wins,
//! otherwise the OS opener (`open -t`, `xdg-open`, `start`). Terminal editors
//! are waited for while the TUI is suspended; GUI openers spawn detached.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Terminal,
    Detached,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Os {
    Mac,
    Linux,
    Windows,
    Other,
}

impl Os {
    fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::Mac
        } else if cfg!(target_os = "linux") {
            Self::Linux
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Other
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Job {
    pub(crate) path: PathBuf,
    pub(crate) program: String,
    pub(crate) args: Vec<String>,
    pub(crate) mode: Mode,
    pub(crate) cwd: PathBuf,
}

impl Job {
    pub(crate) fn from_env(path: &Path, cwd: &Path) -> Result<Self, String> {
        let visual = std::env::var("VISUAL").ok();
        let editor = std::env::var("EDITOR").ok();
        resolve(path, cwd, visual.as_deref(), editor.as_deref(), Os::current())
    }

    pub(crate) fn mode(&self) -> Mode {
        self.mode
    }

    pub(crate) fn run(&self) -> Result<(), String> {
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.args).current_dir(&self.cwd);
        if self.mode == Mode::Detached {
            cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            cmd.spawn().map(|_| ()).map_err(|e| format!("could not open editor {}: {e}", self.program))
        } else {
            let status = cmd.status().map_err(|e| format!("could not start editor {}: {e}", self.program))?;
            if status.success() { Ok(()) } else { Err(format!("editor {} exited with {status}", self.program)) }
        }
    }
}

pub(crate) fn resolve(
    path: &Path,
    cwd: &Path,
    visual: Option<&str>,
    editor: Option<&str>,
    os: Os,
) -> Result<Job, String> {
    let file = path.to_string_lossy().to_string();
    let chosen = [visual, editor].into_iter().flatten().map(str::trim).find(|s| !s.is_empty());
    if let Some(spec) = chosen {
        let parts = split_command(spec);
        if let Some((program, rest)) = parts.split_first() {
            let mut args = rest.to_vec();
            args.push(file);
            return Ok(Job {
                path: path.to_path_buf(),
                program: program.clone(),
                args,
                mode: mode_of(program),
                cwd: cwd.to_path_buf(),
            });
        }
    }
    let (program, args) = match os {
        Os::Mac => ("open", vec!["-t".to_string(), file]),
        Os::Linux => ("xdg-open", vec![file]),
        Os::Windows => ("cmd", vec!["/C".into(), "start".into(), String::new(), file]),
        Os::Other => return Err("no editor found: set $VISUAL or $EDITOR".into()),
    };
    Ok(Job { path: path.to_path_buf(), program: program.into(), args, mode: Mode::Detached, cwd: cwd.to_path_buf() })
}

/// Split an `$EDITOR` value the way a shell would for the common cases:
/// whitespace separates words, quotes group them, backslash escapes.
fn split_command(spec: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote = None;
    let mut escaped = false;
    for c in spec.chars() {
        if escaped {
            cur.push(c);
            escaped = false;
            continue;
        }
        if c == '\\' && quote != Some('\'') {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                cur.push(c);
            }
            continue;
        }
        if matches!(c, '\'' | '"') {
            quote = Some(c);
        } else if c.is_whitespace() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(c);
        }
    }
    if escaped {
        cur.push('\\');
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn mode_of(program: &str) -> Mode {
    let base = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let base = base.strip_suffix(".exe").unwrap_or(base).to_ascii_lowercase();
    if matches!(
        base.as_str(),
        "code"
            | "code-insiders"
            | "codium"
            | "cursor"
            | "subl"
            | "sublime_text"
            | "atom"
            | "mate"
            | "open"
            | "xdg-open"
            | "gio"
            | "notepad"
            | "gedit"
            | "kate"
            | "windsurf"
            | "zed"
            | "zeditor"
            | "idea"
            | "goland"
            | "pycharm"
            | "webstorm"
            | "textmate"
            | "cmd"
    ) {
        return Mode::Detached;
    }
    Mode::Terminal
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p() -> PathBuf {
        PathBuf::from("/work/a.rs")
    }

    fn cwd() -> PathBuf {
        PathBuf::from("/work")
    }

    #[test]
    fn visual_wins_over_editor_and_args_are_parsed() {
        let job = resolve(&p(), &cwd(), Some("nvim -R"), Some("nano"), Os::Mac).unwrap();
        assert_eq!(job.program, "nvim");
        assert_eq!(job.args, ["-R", "/work/a.rs"]);
        assert_eq!(job.mode, Mode::Terminal);
        let quoted = resolve(&p(), &cwd(), Some("'/Applications/My Edit' --wait"), None, Os::Mac).unwrap();
        assert_eq!(quoted.program, "/Applications/My Edit");
        assert_eq!(quoted.args, ["--wait", "/work/a.rs"]);
        let editor = resolve(&p(), &cwd(), None, Some("code --wait"), Os::Linux).unwrap();
        assert_eq!(editor.program, "code");
        assert_eq!(editor.mode, Mode::Detached);
        assert_eq!(resolve(&p(), &cwd(), Some("  "), Some("vi"), Os::Linux).unwrap().program, "vi");
    }

    #[test]
    fn absent_or_blank_editor_falls_back_to_the_os_opener() {
        let mac = resolve(&p(), &cwd(), None, None, Os::Mac).unwrap();
        assert_eq!(mac.program, "open");
        assert_eq!(mac.args, ["-t", "/work/a.rs"]);
        assert_eq!(mac.mode, Mode::Detached);
        let linux = resolve(&p(), &cwd(), Some(""), Some(" "), Os::Linux).unwrap();
        assert_eq!(linux.program, "xdg-open");
        assert_eq!(linux.args, ["/work/a.rs"]);
        assert_eq!(linux.mode, Mode::Detached);
        let win = resolve(&p(), &cwd(), None, None, Os::Windows).unwrap();
        assert_eq!(win.program, "cmd");
        assert_eq!(win.mode, Mode::Detached);
        assert!(resolve(&p(), &cwd(), None, None, Os::Other).is_err());
    }

    #[test]
    fn unknown_editor_commands_are_waited_for() {
        let job = resolve(&p(), &cwd(), None, Some("my-terminal-editor --flag"), Os::Linux).unwrap();
        assert_eq!(job.mode, Mode::Terminal);
        assert_eq!(job.args, ["--flag", "/work/a.rs"]);
    }
}
