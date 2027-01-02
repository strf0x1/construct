//! Finding out, before a shell command runs, which paths outside the sandbox
//! it names.
//!
//! Landlock shows a denial only as EACCES in the command's own output, and a
//! command that throws that output away (`2>/dev/null`, `|| echo missing`)
//! leaves nothing for `paths` to read (#64). So the command's words are read
//! first: absolute, `~`, `$HOME` and `..` paths the policy doesn't allow.
//!
//! The design choice: only paths that exist count. A word that only looks
//! like a path ("/api/users" in a grep pattern) never prompts, and a path that
//! really doesn't exist keeps its truthful "No such file". A path built at
//! run time (`$DIR/x`, `cd /srv && cat x`) is missed here; the output
//! heuristic still covers it when the command lets its errors through. Text a
//! command only carries (a heredoc's body, a search pattern) names no place
//! outside the sandbox, though a secret file in it still counts (ADR 0111).

mod home;
mod words;

use super::Access;
use super::grants::protected;
use crate::sandbox::Policy;
use crate::sandbox::secret_files::ssh_approval;
use home::home_tools;
pub use home::settings;
use std::path::{Path, PathBuf};
pub use words::hides_errors;
use words::{Word, secret_glob_hits, words};

/// `find` tests whose next word is a pattern, not a place the command reads.
const PATTERN_FLAGS: &[&str] =
    &["-name", "-iname", "-path", "-ipath", "-wholename", "-iwholename", "-regex", "-iregex", "-lname", "-ilname"];

/// The wire names of the tools the policy's asks and messages mention: the
/// shell it asks about, and the ones that reach what lives in construct's own
/// home. The policy owns the words around the names; whoever builds the
/// session (`tools::Ctx`) owns the names, so `permission` does not depend on
/// `tools`.
#[derive(Debug, Clone, Copy, Default)]
pub struct PolicyTools {
    pub shell: &'static str,
    /// The tools below are named only when this build has them (#271): a
    /// tool crate's source fills its own in (`ToolSource::policy_tools`).
    pub skill_view: Option<&'static str>,
    pub skill_manage: Option<&'static str>,
    pub memory: Option<&'static str>,
    /// The past-sessions tool, when this build has one (#271).
    pub journal_query: Option<&'static str>,
    /// The coordinator's peer tool, when this home has a hub (#366).
    pub peer: Option<&'static str>,
    /// The file editor, which changes `config.toml` through its broker (#555).
    pub edit: Option<&'static str>,
}

/// The paths a command names that its policy won't let it read, by what the
/// user can be asked about them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outside {
    /// Specific places a prompt may offer.
    pub ask: Vec<PathBuf>,
    /// `/`, `$HOME` or a folder above it: nobody wants to grant those.
    pub broad: Vec<PathBuf>,
    /// construct's own home: reached through its tools, never the shell.
    pub construct: Vec<PathBuf>,
    /// `~/.ssh` and the like (`grants::protected`).
    pub protected: Vec<PathBuf>,
    /// Secret files matched by the unified deny list (`.env`, `*.pem`, etc., #450):
    /// refused before spawning so workspace secrets cannot be read via `cat .env`.
    pub secret: Vec<PathBuf>,
    /// Places the command's output says it couldn't write (`with_found`):
    /// never named ahead, since a command's words don't say what it writes.
    pub write: Vec<PathBuf>,
}

impl Outside {
    pub fn is_empty(&self) -> bool {
        self.ask.is_empty()
            && self.broad.is_empty()
            && self.construct.is_empty()
            && self.protected.is_empty()
            && self.secret.is_empty()
            && self.write.is_empty()
    }

    /// This set plus the places a command's output showed it was refused
    /// (`blocked_in`), each once: a command that hid its denial behind exit
    /// 0 (`| head`) is told about them as if it had named them (#553).
    pub fn with_found(mut self, access: Access, paths: Vec<PathBuf>) -> Self {
        let home = std::env::var_os("HOME").map(|h| Policy::real(Path::new(&h)));
        for p in paths {
            let lists = [&self.ask, &self.broad, &self.construct, &self.protected, &self.secret, &self.write];
            if lists.iter().any(|l| l.contains(&p)) {
                continue;
            }
            let list = match access {
                Access::Write => &mut self.write,
                Access::Read if p == Path::new("/") || home.as_ref().is_some_and(|h| h.starts_with(&p)) => {
                    &mut self.broad
                }
                Access::Read => &mut self.ask,
            };
            list.push(p);
        }
        self
    }

    /// This set less what `policy` now allows (after the user approved some).
    pub fn still_blocked(self, policy: &Policy) -> Self {
        let keep = |v: Vec<PathBuf>| v.into_iter().filter(|p| policy.check_read(p).is_err()).collect();
        Self {
            ask: keep(self.ask),
            broad: keep(self.broad),
            construct: keep(self.construct),
            protected: keep(self.protected),
            secret: keep(self.secret),
            write: self.write.into_iter().filter(|p| policy.check_write(p).is_err()).collect(),
        }
    }

    /// What the model is told, one bracketed line per kind; empty when
    /// nothing was blocked. `skills` is where skill files can be read.
    pub fn note(&self, construct_home: &Path, skills: &Path, tools: &PolicyTools) -> String {
        let mut out = vec![];
        let specific: Vec<&PathBuf> = self.ask.iter().chain(&self.protected).collect();
        if !specific.is_empty() {
            let (is, it) = if specific.len() == 1 { ("is", "it") } else { ("are", "them") };
            let tmp = if specific.iter().any(|p| is_temp_path(p)) {
                " For temporary scratch files, use $TMPDIR (which is private and writable) instead."
            } else {
                ""
            };
            out.push(format!(
                "[sandbox: {} {is} outside the sandbox, so this command couldn't read {it} or write to {it}. A missing-file error, an empty result or a fallback message about {it} doesn't mean {it} isn't there.{tmp}]",
                list(&specific)
            ));
        }
        if !self.broad.is_empty() {
            out.push(format!(
                "[sandbox: only the workspace, system paths and toolchains are visible under {}, so a search there misses everything else. Search the workspace, or ask the user where the file is.]",
                list(&self.broad.iter().collect::<Vec<_>>())
            ));
        }
        if !self.construct.is_empty() {
            out.push(format!(
                "[sandbox: construct's own files ({}) aren't reachable from the shell.{}{}]",
                construct_home.display(),
                home_tools(tools, skills),
                settings(tools, construct_home)
            ));
        }
        if !self.secret.is_empty() {
            let (is, it) = if self.secret.len() == 1 { ("is", "it") } else { ("are", "them") };
            out.push(format!(
                "[sandbox: {} {is} blocked as a secret file, so the shell may not read {it}.]",
                list(&self.secret.iter().collect::<Vec<_>>())
            ));
        }
        if !self.write.is_empty() {
            let (is, it) = if self.write.len() == 1 { ("is", "it") } else { ("are", "them") };
            let tmp = if self.write.iter().any(|p| is_temp_path(p)) {
                " For temporary scratch files, use $TMPDIR (which is private and writable) instead."
            } else {
                ""
            };
            out.push(format!(
                "[sandbox: {} {is} outside the sandbox, so this command couldn't write to {it}. Exit code 0 or a success message doesn't mean the change was made.{tmp}]",
                list(&self.write.iter().collect::<Vec<_>>())
            ));
        }
        out.join("\n")
    }
}

fn list(paths: &[&PathBuf]) -> String {
    paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")
}

fn is_temp_path(p: &Path) -> bool {
    crate::sandbox::is_darwin_user_temp(p)
        || p.starts_with("/tmp")
        || p.starts_with("/private/tmp")
        || p.starts_with("/var/tmp")
}

/// The paths outside `policy` (or secret files denied by it) that `command`,
/// run in `cwd`, names.
pub fn outside(policy: &Policy, command: &str, cwd: &Path) -> Outside {
    let home = std::env::var_os("HOME").map(|h| Policy::real(Path::new(&h)));
    let construct = crate::home::Paths::resolve().ok().map(|p| Policy::real(&p.home));
    find(policy, command, cwd, home.as_deref(), construct.as_deref())
}

fn find(policy: &Policy, command: &str, cwd: &Path, home: Option<&Path>, construct: Option<&Path>) -> Outside {
    let (data, args): (Vec<Word>, Vec<Word>) = words(command).into_iter().partition(|w| w.data);
    let mut out = classify(policy, named(policy, args, cwd, home), home, construct);
    for p in classify(policy, named(policy, data, cwd, home), home, construct).secret {
        if !out.secret.contains(&p) {
            out.secret.push(p);
        }
    }
    out
}

fn classify(policy: &Policy, paths: Vec<(PathBuf, PathBuf)>, home: Option<&Path>, construct: Option<&Path>) -> Outside {
    let mut out = Outside::default();
    for (raw, p) in paths {
        if policy.check_read(&raw).is_ok() && policy.check_read(&p).is_ok() {
            continue;
        }
        let list = if p == Path::new("/") || home.is_some_and(|h| h.starts_with(&p)) {
            &mut out.broad
        } else if construct.is_some_and(|c| p.starts_with(c)) {
            &mut out.construct
        } else if let Some(place) = ssh_approval(&p) {
            // One `~/.ssh` grant covers known_hosts, config and identity files.
            if !out.ask.contains(&place) {
                out.ask.push(place);
            }
            continue;
        } else if protected(&p) {
            &mut out.protected
        } else if policy.is_secret_denied(&raw) || policy.is_secret_denied(&p) {
            &mut out.secret
        } else {
            &mut out.ask
        };
        if !list.contains(&p) {
            list.push(p);
        }
    }
    out
}

/// Existing places `words` name, `(unresolved, real)`, in order, once.
fn named(policy: &Policy, words: Vec<Word>, cwd: &Path, home: Option<&Path>) -> Vec<(PathBuf, PathBuf)> {
    let mut out: Vec<(PathBuf, PathBuf)> = vec![];
    let mut skip_next = false;
    for Word { text: word, literal, .. } in words {
        if std::mem::take(&mut skip_next) {
            continue;
        }
        if PATTERN_FLAGS.contains(&word.as_str()) {
            skip_next = true;
            continue;
        }
        // `--file=/srv/x` or `--env-file=.env`: the value is the place.
        let value = match word.split_once('=') {
            Some((_, v)) if !word.starts_with('/') => v,
            _ => &word,
        };
        if value.contains(['*', '?', '[']) {
            for hit in secret_glob_hits(policy, value, cwd) {
                let real = Policy::real(&hit);
                if !out.iter().any(|(_, r)| r == &real) {
                    out.push((hit, real));
                }
            }
            continue;
        }
        let Some(p) = place(value, literal, cwd, home) else { continue };
        if std::fs::symlink_metadata(&p).is_err() {
            continue;
        }
        let real = Policy::real(&p);
        if !out.iter().any(|(_, r)| r == &real) {
            out.push((p, real));
        }
    }
    out
}

/// `word` as a path, when it is one: absolute, `~`/`$HOME` (unless written
/// in single quotes), `..`, or a workspace-relative path (so secret files
/// like `.env` are caught before spawning).
fn place(word: &str, literal: bool, cwd: &Path, home: Option<&Path>) -> Option<PathBuf> {
    if word.is_empty() || word == "." || word.starts_with('-') {
        return None;
    }
    let from_home = |rest: &str| home.map(|h| h.join(rest.trim_start_matches('/')));
    let p = if word.starts_with('/') {
        PathBuf::from(word)
    } else if word.starts_with("${HOME}") || word.starts_with("$HOME") {
        if literal {
            return None;
        }
        let rest = word.strip_prefix("${HOME}").or_else(|| word.strip_prefix("$HOME"))?;
        from_home(rest)?
    } else if let Some(rest) = word.strip_prefix('~').filter(|r| r.is_empty() || r.starts_with('/')) {
        if literal {
            return None;
        }
        from_home(rest)?
    } else {
        cwd.join(word)
    };
    let s = p.to_string_lossy();
    Some(if s.len() > 1 { PathBuf::from(s.trim_end_matches('/')) } else { p })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_split_like_a_shell() {
        let w: Vec<String> =
            words(r#"ls -la "/a b/" 2>/dev/null || echo 'x y'; cat ~/f\ g"#).into_iter().map(|w| w.text).collect();
        assert_eq!(w, ["ls", "-la", "/a b/", "2", "/dev/null", "echo", "x y", "cat", "~/f g"]);
        assert_eq!(words("echo '~/x'").iter().map(|w| w.literal).collect::<Vec<_>>(), [false, true]);
    }

    /// The layout of the user-testing session (#64), under a temp dir: the
    /// workspace was /tmp/ptest/work, with a sibling folder beside it.
    struct World {
        root: PathBuf,
        home: PathBuf,
        construct: PathBuf,
        work: PathBuf,
        ptest: PathBuf,
        policy: Policy,
    }

    fn world(name: &str) -> World {
        let root = std::env::temp_dir().join(format!("construct-named-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (home, ptest) = (root.join("home"), root.join("ptest"));
        let (construct, work) = (home.join(".construct"), ptest.join("work"));
        for d in [
            construct.join("skills/create-verification"),
            home.join(".config"),
            home.join(".local"),
            work.clone(),
            ptest.join("sibling"),
        ] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(ptest.join("sibling/other.txt"), "more\n").unwrap();
        std::fs::write(ptest.join("notes.txt"), "n\n").unwrap();
        let real = |p: &Path| Policy::real(p);
        let policy = Policy {
            read: vec![real(&work)],
            write: vec![real(&work), "/dev/null".into()],
            system: ["/usr", "/bin", "/etc", "/proc", "/sys"].iter().map(PathBuf::from).collect(),
            ..Default::default()
        };
        let (home, construct, work, ptest) = (real(&home), real(&construct), real(&work), real(&ptest));
        World { root, home, construct, work, ptest, policy }
    }

    impl World {
        /// A command from the session's journal, with its paths moved here.
        fn run(&self, cmd: &str) -> Outside {
            let cmd = cmd
                .replace("/tmp/ptest", &self.ptest.display().to_string())
                .replace("/home/brandon", &self.home.display().to_string());
            find(&self.policy, &cmd, &self.work, Some(&self.home), Some(&self.construct))
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// Every shell command of session 20261023-034723-c3ca (and its
    /// neighbours), as the journal recorded it, with what each one names.
    #[test]
    fn the_user_testing_session_replays_as_expected() {
        let w = world("replay");
        let (ptest, sibling) = (w.ptest.clone(), w.ptest.join("sibling"));
        let ask = |v: Vec<PathBuf>| Outside { ask: v, ..Default::default() };
        let broad = Outside { broad: vec!["/".into()], ..Default::default() };
        let broad_and_home =
            Outside { broad: vec!["/".into()], construct: vec![w.construct.clone()], ..Default::default() };
        let cases: &[(&str, Outside)] = &[
            // seq 37, 43: the fallback said "does not exist" for a folder that did.
            (
                r#"ls -la /tmp/ptest/sibling/ 2>/dev/null || echo "Directory does not exist"; echo "---"; ls -la /tmp/ptest/ 2>/dev/null || echo "ptest dir does not exist""#,
                ask(vec![sibling.clone(), ptest.clone()]),
            ),
            (r#"ls -la /tmp/ptest/ 2>/dev/null || echo "ptest directory not found""#, ask(vec![ptest.clone()])),
            // seq 68: a typo; "No such file" is the truth, so nothing is said.
            (r#"ls -la /tmp/ptest/subling/ 2>&1 || echo "Directory does not exist""#, Outside::default()),
            ("ls -la /tmp/ptest/ 2>&1", ask(vec![ptest.clone()])),
            ("ls -la /tmp/ptest/sibling/ 2>&1", ask(vec![sibling.clone()])),
            (
                r#"find /tmp/ptest -name "notes.txt" 2>&1; echo "---"; cat /tmp/ptest/sibling/other.txt"#,
                ask(vec![ptest.clone(), sibling.join("other.txt")]),
            ),
            // seq 165-268: hunting the skill across the whole disk.
            (
                r#"find / -name "SKILL.md" -not -path "/proc/*" -not -path "/sys/*" 2>/dev/null | head -20; echo "---"; ls -la /home/brandon/.construct/ 2>/dev/null"#,
                broad_and_home.clone(),
            ),
            (
                r#"ls -la /tmp/ptest/work/ 2>&1; echo "==="; find / -type d -name "references" -not -path "/proc/*" -not -path "/sys/*" 2>/dev/null | head -10; echo "==="; find / -type d -name "skills" -not -path "/proc/*" -not -path "/sys/*" 2>/dev/null | head -10"#,
                broad.clone(),
            ),
            (
                r#"find / -path /proc -prune -o -path /sys -prune -o -type d -iname "*skill*" -print 2>/dev/null | grep -v proc | grep -v sys | head -20"#,
                broad.clone(),
            ),
            (
                r#"find / -path /proc -prune -o -path /sys -prune -o -name "create-verification*" -print 2>/dev/null | head -20"#,
                broad.clone(),
            ),
            (
                r#"find / -path /proc -prune -o -path /sys -prune -o -name "SKILL.md" -print 2>/dev/null; echo "---"; ls -la /home/brandon/.construct/ 2>/dev/null; echo "---"; ls -la /tmp/ptest/work/ 2>/dev/null"#,
                broad_and_home,
            ),
            (
                r#"ls -la ~/.config/ 2>/dev/null | head -30; echo "==="; ls -la ~/.local/ 2>/dev/null | head -30"#,
                ask(vec![w.home.join(".config"), w.home.join(".local")]),
            ),
            // A child's call (session 20261023-051028-b93b).
            (r#"ls -la /tmp/ptest/ 2>&1 || echo "Cannot list /tmp/ptest/""#, ask(vec![ptest.clone()])),
        ];
        for (cmd, want) in cases {
            assert_eq!(&w.run(cmd), want, "{cmd}");
        }
    }

    #[test]
    fn inside_the_policy_patterns_and_quoted_tildes_name_nothing() {
        let w = world("inside");
        assert!(w.run("cat /tmp/ptest/work/x; grep -r /api/users src").is_empty());
        assert!(w.run("find /usr -name '*.so' 2>/dev/null").is_empty());
        assert!(w.run("echo '~/.config'").is_empty());
        assert_eq!(w.run("ls ../sibling").ask, [w.ptest.join("sibling")]);
        assert_eq!(w.run("ls $HOME/.config").ask, [w.home.join(".config")]);
        assert_eq!(w.run("ls ~").broad, std::slice::from_ref(&w.home));
        assert_eq!(w.run("tool --input=/tmp/ptest/notes.txt").ask, [w.ptest.join("notes.txt")]);
    }

    /// Commands construct counted as blocked, or refused to run, in the six
    /// projects of 2027-01-02, none of which touched anything outside.
    #[test]
    fn code_patterns_and_sums_name_nothing() {
        let w = world("data");
        for cmd in [
            "cat > server.py <<'EOF'\nif p == '/':\n    body = b'<p>Hello</p>'\nEOF\npython3 server.py",
            "python3 - <<PY\nx = a / 2  # don't\nopen('/tmp/ptest/notes.txt')\nPY",
            "cat <<-E >> SPEC.md\n\tthe root / or ~\n\tE\necho done",
            "grep -abo '/tmp/ptest' blob | head; LC_ALL=C grep -A 3 -F /tmp/ptest blob",
            "sed -n '/tmp/ptest/p' notes; rg -e /tmp/ptest src",
            "echo $((total / 2)) # half of / here",
        ] {
            assert_eq!(w.run(cmd), Outside::default(), "{cmd}");
        }
    }

    #[test]
    fn what_a_command_really_opens_is_still_named() {
        let w = world("opens");
        let notes = w.ptest.join("notes.txt");
        for cmd in [
            "cat > x <<'EOF'\n/\nEOF\ncat /tmp/ptest/notes.txt",
            "cat <<E | wc -l; cat /tmp/ptest/notes.txt\n/\nE",
            "bash <<'EOF'\ncat /tmp/ptest/notes.txt\nEOF",
            "grep hi /tmp/ptest/notes.txt",
            "grep -f /tmp/ptest/notes.txt src",
            "grep -rf pats /tmp/ptest/notes.txt",
            "echo $((1 + 2)) && cat \\\n/tmp/ptest/notes.txt",
            "wc <<< x /tmp/ptest/notes.txt",
        ] {
            assert_eq!(w.run(cmd).ask, std::slice::from_ref(&notes), "{cmd}");
        }
        assert_eq!(w.run("find / -name x").broad, [Path::new("/")]);
    }

    /// The sandbox can't refuse a secret inside the workspace, so this check
    /// is all there is: it reads every word, data or not.
    #[test]
    fn secrets_are_found_in_data_too() {
        let w = world("secret-data");
        let env = w.work.join(".env");
        std::fs::write(&env, "K=v\n").unwrap();
        for cmd in ["python3 - <<'E'\nprint(open('.env').read())\nE", "grep -z 9 .env", "sed p .env", "cat .env"] {
            assert_eq!(w.run(cmd).secret, std::slice::from_ref(&env), "{cmd}");
        }
    }

    #[test]
    fn hidden_errors_are_told_from_shown_ones() {
        for cmd in ["ls /x 2>/dev/null", "ls /x &>log", "ls /x 2>&1 | head", "ls /x |& head", "a 2>&1; b 2>/dev/null"] {
            assert!(hides_errors(cmd), "{cmd}");
        }
        for cmd in ["ls /x", "ls /x | head", "ls /x 2>&1", "ls /x 2>&1 || echo no"] {
            assert!(!hides_errors(cmd), "{cmd}");
        }
    }

    #[test]
    fn approving_some_leaves_the_rest_in_the_note() {
        let w = world("note");
        let out = w
            .run("ls /tmp/ptest/sibling /tmp/ptest/notes.txt")
            .still_blocked(&w.policy.widened(&[w.ptest.join("sibling")], &[]));
        assert_eq!(out.ask, [w.ptest.join("notes.txt")]);
        let note = out.note(&w.construct, &w.construct.join("skills"), &PolicyTools::default());
        assert!(
            note.contains("notes.txt is outside the sandbox") && note.contains("doesn't mean it isn't there"),
            "{note}"
        );
        assert_eq!(Outside::default().note(&w.construct, &w.construct, &PolicyTools::default()), "");
    }

    #[test]
    fn what_the_output_showed_joins_the_note_once_and_writes_say_so() {
        let w = world("found");
        let home = Policy::real(Path::new(&std::env::var_os("HOME").unwrap()));
        let notes = w.ptest.join("notes.txt");
        let out = Outside { ask: vec![notes.clone()], ..Default::default() }
            .with_found(Access::Read, vec![notes.clone(), home.clone()])
            .with_found(Access::Write, vec![w.ptest.join("sibling")]);
        assert_eq!(out.ask, [notes]);
        assert_eq!(out.broad, [home]);
        assert_eq!(out.write, [w.ptest.join("sibling")]);
        let note = out.note(&w.construct, &w.construct.join("skills"), &PolicyTools::default());
        assert!(note.contains("sibling is outside the sandbox, so this command couldn't write to it"), "{note}");
        // A write the user then allowed is no longer blocked.
        assert!(out.still_blocked(&w.policy.widened(&[], std::slice::from_ref(&w.ptest))).write.is_empty());
        std::fs::remove_dir_all(&w.root).unwrap();
    }
}
