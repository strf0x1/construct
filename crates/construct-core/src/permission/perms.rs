//! `Perms`: one per agent session, between the tools and whoever can answer.
//!
//! Order of events for a blocked path: the sandbox policy widened by what the
//! session has already approved says no; the path is not protected; the user
//! is asked (racing the turn's cancel, so Esc dismisses the question); the
//! answer is applied (once: only this check passes; session: remembered;
//! always: also written to `config.toml`) and journaled as `Event::Access`.
//! Config the user wrote by hand is already inside `Policy`, so it never
//! reaches here.

use super::grants::{Roots, folder_for, runs_outside};
use super::persist;
use super::rules::Rules;
use super::{Access, Ask, Decision, NoAsk, PathAsk, Request, Verdict};
use crate::config::{ClassifierMode, DEFAULT_CLASSIFIER_MAX_DENIALS, JevConfig, PermissionMode, PermissionsConfig};
use crate::event::{Event, Events};
use crate::home::Paths;
use crate::journal::Writer;
use crate::sandbox::Policy;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc::WeakUnboundedSender;
use tokio::sync::watch;

pub use ask::ShellReadSplit;
pub(super) use unsandboxed::OPERATION as UNSANDBOXED;
pub(crate) use unsandboxed::OWN_PERMISSIONS;

#[derive(Default)]
pub(super) struct TurnState {
    pub(super) user_request: String,
    pub(super) cwd: String,
    pub(super) classifier_denials: usize,
}

pub struct Perms {
    pub(super) paths: Paths,
    pub(super) operations: Mutex<Vec<super::OperationAsk>>,
    /// Scoped operation grant keys approved for this session or loaded from
    /// `[github] allow` (e.g. `"gh:write:owner/repo"`, #496).
    pub(super) operation_grants: Mutex<Vec<String>>,
    /// Exact shell commands approved for this session (`Request::Command`, #451).
    pub(super) commands: Mutex<Vec<String>>,
    /// Active session permission mode (`default`, `auto`, `strict`), switchable via `/mode`.
    mode: Mutex<PermissionMode>,
    /// Deterministic allow/ask/deny rules compiled from `[permissions]`.
    pub(super) rules: Mutex<Rules>,
    /// Tier 2 Jev classifier mode (`off`, `shadow`, `enforce`) and per-turn denial cap (#451).
    pub(super) classifier: ClassifierMode,
    pub(super) classifier_max_denials: usize,
    pub(super) jev: Option<JevConfig>,
    pub(super) turn: Mutex<TurnState>,
    /// The session's sandbox policy before any approval.
    base: Policy,
    ask: Mutex<Arc<dyn Ask>>,
    grants: Mutex<Roots>,
    /// Every path the user said yes to this session, even for one call: the
    /// shell's stop-after breaker still asks about these (#553).
    approved: Mutex<Vec<PathBuf>>,
    /// The user said no to shell commands without a sandbox (ADR 0087).
    declined_unsandboxed: Mutex<bool>,
    /// Weak: a sender kept here would hold the event stream open, and the
    /// printer at the other end waits for every sender to be gone.
    sink: Mutex<Option<(Arc<Writer>, WeakUnboundedSender<Event>)>>,
    tools: super::PolicyTools,
    /// MCP entries the user approved in a `config.toml` edit (#555).
    pub(super) approved_mcp: Mutex<std::collections::BTreeMap<String, crate::config::McpServer>>,
    /// MCP entries the user allowed for this session only in an edit (#580).
    pub(super) session_mcp: Mutex<std::collections::BTreeMap<String, crate::config::McpServer>>,
}

/// `fut`, unless the turn is cancelled first.
pub(super) async fn raced(fut: impl Future<Output = Decision>, mut cancel: watch::Receiver<bool>) -> Decision {
    tokio::pin!(fut);
    loop {
        if *cancel.borrow() {
            return Decision::CANCEL;
        }
        tokio::select! {
            d = &mut fut => return d,
            r = cancel.changed() => if r.is_err() { return fut.await },
        }
    }
}

mod ask;
mod command;
pub(super) mod tier2;
mod unsandboxed;

impl Perms {
    pub fn new(paths: &Paths, base: Policy) -> Self {
        Self {
            paths: paths.clone(),
            operations: Mutex::new(Vec::new()),
            operation_grants: Mutex::new(Vec::new()),
            commands: Mutex::new(Vec::new()),
            mode: Mutex::new(PermissionMode::Default),
            rules: Mutex::default(),
            classifier: ClassifierMode::Off,
            classifier_max_denials: DEFAULT_CLASSIFIER_MAX_DENIALS,
            jev: None,
            turn: Mutex::new(TurnState::default()),
            base,
            ask: Mutex::new(Arc::new(NoAsk)),
            grants: Mutex::new(Roots::default()),
            approved: Mutex::new(Vec::new()),
            declined_unsandboxed: Mutex::new(false),
            sink: Mutex::new(None),
            tools: super::PolicyTools::default(),
            approved_mcp: Mutex::default(),
            session_mcp: Mutex::default(),
        }
    }

    /// Build a session's `Perms` from its sandbox policy, tool names, and config (#451).
    pub fn for_session(
        paths: &Paths,
        base: Policy,
        tools: super::PolicyTools,
        permissions: &PermissionsConfig,
        jev: &JevConfig,
    ) -> Self {
        Self::new(paths, base).with_tools(tools).with_permissions(permissions).with_jev(jev)
    }

    /// Apply `[permissions]` mode, classifier settings, and deterministic rules (#451).
    pub fn with_permissions(mut self, cfg: &PermissionsConfig) -> Self {
        self.mode = Mutex::new(cfg.mode);
        self.rules = Mutex::new(Rules::from_config(cfg));
        self.classifier = cfg.classifier;
        self.classifier_max_denials = cfg.max_denials();
        self
    }

    /// Pre-load persistent scoped grants (such as `[github] allow`, #496).
    pub fn with_operation_grants(self, grants: &[String]) -> Self {
        let mut list = self.operation_grants.lock().unwrap_or_else(|e| e.into_inner());
        for g in grants {
            let trimmed = g.trim();
            if !trimmed.is_empty() && !list.iter().any(|x| x.eq_ignore_ascii_case(trimmed)) {
                list.push(trimmed.to_string());
            }
        }
        drop(list);
        self
    }

    /// Attach `[jev]` config for Tier 2 safety classification (`shadow`/`enforce`, #451).
    pub fn with_jev(mut self, cfg: &JevConfig) -> Self {
        self.jev = Some(cfg.clone());
        self
    }

    /// Reset per-turn classifier denial count and record the sanitized turn request (#451).
    pub fn begin_turn(&self, user_request: Option<&str>, cwd: &Path) {
        let mut turn = self.turn.lock().unwrap_or_else(|e| e.into_inner());
        turn.user_request = user_request.unwrap_or("").to_string();
        turn.cwd = cwd.display().to_string();
        turn.classifier_denials = 0;
    }

    pub fn mode(&self) -> PermissionMode {
        *self.mode.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_mode(&self, mode: PermissionMode) {
        *self.mode.lock().unwrap_or_else(|e| e.into_inner()) = mode;
    }

    /// Name the tools that reach construct's home, for the denials that point at them.
    pub fn with_tools(mut self, tools: super::PolicyTools) -> Self {
        self.tools = tools;
        self
    }

    pub fn tools(&self) -> &super::PolicyTools {
        &self.tools
    }

    /// Who answers from now on (the TUI's prompt, or an ACP client).
    pub fn set_ask(&self, ask: Arc<dyn Ask>) {
        *self.ask.lock().unwrap_or_else(|e| e.into_inner()) = ask;
    }

    /// Where decisions are recorded; set at the start of each turn.
    pub fn set_sink(&self, journal: Arc<Writer>, tx: Events) {
        *self.sink.lock().unwrap_or_else(|e| e.into_inner()) = Some((journal, tx.downgrade()));
    }

    pub(super) fn asker(&self) -> Arc<dyn Ask> {
        // A poisoned lock means a panic mid-assignment; the value is still usable.
        self.ask.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(super) fn grants(&self) -> std::sync::MutexGuard<'_, Roots> {
        self.grants.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn record(&self, ev: Event) {
        if let Some((journal, tx)) = &*self.sink.lock().unwrap_or_else(|e| e.into_inner())
            && let Some(tx) = tx.upgrade()
        {
            journal.emit(ev, &tx);
        }
    }

    /// The sandbox policy plus what this session has approved.
    pub fn policy(&self) -> Policy {
        let r = self.grants();
        self.base.widened(&r.read, &r.write)
    }

    /// Whether the user has said yes, at least once this session, to a place
    /// holding each of `paths`.
    pub fn approved_all(&self, paths: &[PathBuf]) -> bool {
        let approved = self.approved.lock().unwrap_or_else(|e| e.into_inner());
        paths.iter().all(|p| approved.iter().any(|a| p.starts_with(a)))
    }

    /// The roots a decision grants: the folder only if the request's own
    /// folder is one `folder_for` would offer for that path (a request is not
    /// taken at its word).
    fn granted(req: &PathAsk, d: Decision) -> Vec<PathBuf> {
        let paths: Vec<PathBuf> = req.paths.iter().map(PathBuf::from).collect();
        if d.folder
            && let ([only], Some(folder)) = (paths.as_slice(), &req.folder)
            && folder_for(only).as_deref() == Some(Path::new(folder))
        {
            return vec![PathBuf::from(folder)];
        }
        paths
    }

    /// Remember (and for `Always`, write) what `d` granted. A failure to
    /// write is reported, and the grant still holds for the session.
    fn apply(&self, req: &PathAsk, d: Decision, roots: &[PathBuf]) -> Option<String> {
        if !matches!(d.verdict, Verdict::Session | Verdict::Always) {
            return None;
        }
        let mut g = self.grants();
        for r in roots {
            g.add(req.access, r.clone());
        }
        drop(g);
        if d.verdict == Verdict::Always {
            for r in roots {
                if let Err(e) = persist::allow_path(&self.paths, req.access == Access::Write, r) {
                    return Some(format!("couldn't save {} to config.toml: {e:#}", r.display()));
                }
            }
        }
        None
    }

    /// Put `req` to the user. A write where the user's shell runs commands
    /// from is offered for this call only, with no folder, and any lasting
    /// answer to it is taken as a no (#554).
    async fn ask_paths(
        &self,
        mut req: PathAsk,
        source: Option<String>,
        reason: Option<String>,
        cancel: watch::Receiver<bool>,
    ) -> Option<(Verdict, Vec<PathBuf>)> {
        let ask = self.asker();
        if !ask.interactive() {
            return None;
        }
        if req.access == Access::Write && req.paths.iter().any(|p| runs_outside(Path::new(p), &self.base)) {
            req.once_only = true;
            req.folder = None;
        }
        let d = match raced(ask.ask(Request::Path(req.clone())), cancel).await {
            d if req.once_only && matches!(d.verdict, Verdict::Session | Verdict::Always) => Decision::DENY,
            d => d,
        };
        let roots = Self::granted(&req, d);
        if d.verdict.allows() {
            self.approved.lock().unwrap_or_else(|e| e.into_inner()).extend(roots.iter().cloned());
        }
        if let Some(error) = self.apply(&req, d, &roots) {
            self.record(Event::Error { message: error });
        }
        self.record(Event::Access {
            agent: String::new(),
            tool: req.tool.clone(),
            access: req.access.word().into(),
            paths: roots.iter().map(|p| p.display().to_string()).collect(),
            decision: d.verdict.word().into(),
            source,
            reason,
        });
        Some((d.verdict, roots))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// Answers from a script and remembers what it was asked.
    struct Script {
        answers: Mutex<VecDeque<Decision>>,
        asked: Mutex<Vec<Request>>,
    }

    impl Script {
        fn new(answers: &[Verdict]) -> Arc<Self> {
            let answers = answers.iter().map(|v| Decision { verdict: *v, folder: false }).collect();
            Arc::new(Self { answers: Mutex::new(answers), asked: Mutex::new(vec![]) })
        }
        fn asked(&self) -> Vec<Request> {
            self.asked.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl Ask for Script {
        async fn ask(&self, req: Request) -> Decision {
            self.asked.lock().unwrap().push(req);
            self.answers.lock().unwrap().pop_front().unwrap_or(Decision::DENY)
        }
    }

    /// A policy covering `work`, and a file outside it.
    fn setup(tag: &str) -> (Perms, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("construct-perms-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (work, other) = (root.join("work"), root.join("other"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("f.txt"), "x").unwrap();
        let (work, file) = (work.canonicalize().unwrap(), other.canonicalize().unwrap().join("f.txt"));
        let policy = Policy { read: vec![work.clone()], write: vec![work], ..Default::default() };
        (Perms::new(&Paths { home: root.join("home") }, policy), file, root)
    }

    fn no_cancel() -> watch::Receiver<bool> {
        watch::channel(false).1
    }

    #[tokio::test]
    async fn once_passes_that_check_only_and_session_passes_the_rest() {
        let (perms, file, _) = setup("once");
        let ask = Script::new(&[Verdict::Once, Verdict::Session]);
        perms.set_ask(ask.clone());
        assert!(perms.path("read", Access::Read, &file, no_cancel()).await.is_ok());
        assert!(perms.policy().check_read(&file).is_err(), "once is not remembered");
        assert!(perms.path("read", Access::Read, &file, no_cancel()).await.is_ok());
        assert!(perms.path("read", Access::Read, &file, no_cancel()).await.is_ok());
        assert_eq!(ask.asked().len(), 2, "the third check needed no question");
        // Even the once is remembered as something the user said yes to.
        assert!(perms.approved_all(std::slice::from_ref(&file)));
        assert!(!perms.approved_all(&[file.with_file_name("g.txt")]));
        // Read does not grant write.
        assert!(perms.path("write", Access::Write, &file, no_cancel()).await.is_err());
    }

    #[tokio::test]
    async fn a_decision_nobody_made_is_a_denial_with_no_record() {
        let (perms, file, _) = setup("noask");
        let err = perms.path("read", Access::Read, &file, no_cancel()).await.unwrap_err();
        assert!(err.starts_with("blocked by the sandbox") && !err.contains("declined"), "{err}");
    }

    #[tokio::test]
    async fn interrupting_beats_a_question_nobody_answers() {
        struct Never;
        #[async_trait::async_trait]
        impl Ask for Never {
            async fn ask(&self, _: Request) -> Decision {
                std::future::pending().await
            }
        }
        let (perms, file, _) = setup("cancel");
        perms.set_ask(Arc::new(Never));
        let (tx, rx) = watch::channel(false);
        let pending = perms.path("read", Access::Read, &file, rx);
        tokio::pin!(pending);
        assert!(tokio::time::timeout(std::time::Duration::from_millis(50), &mut pending).await.is_err());
        tx.send_replace(true);
        assert!(pending.await.is_err());
    }

    /// #554: a write under a directory on `PATH` is offered once only, and a
    /// session answer to it (a client that ignored the offer) grants nothing.
    #[tokio::test]
    async fn a_write_where_the_shell_finds_commands_is_once_only() {
        let (perms, _, root) = setup("onpath");
        let other = root.join("other").canonicalize().unwrap();
        // `PATH` is the process's; a directory already on it outside the
        // workspace is what the rule is about, so use one when there is one.
        let Some(dir) = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
            .and_then(|dirs| dirs.into_iter().find(|d| d.is_absolute() && d.is_dir() && !d.starts_with(&root)))
        else {
            return;
        };
        let ask = Script::new(&[Verdict::Session, Verdict::Once, Verdict::Session]);
        perms.set_ask(ask.clone());
        let tool = dir.join("tool554");
        assert!(perms.path("write", Access::Write, &tool, no_cancel()).await.is_err(), "session is refused");
        assert!(perms.path("write", Access::Write, &tool, no_cancel()).await.is_ok(), "once is allowed");
        assert!(perms.policy().check_write(&tool).is_err(), "nothing was remembered");
        // Elsewhere the full set is still on offer.
        assert!(perms.path("write", Access::Write, &other.join("f.txt"), no_cancel()).await.is_ok());
        let offers: Vec<Vec<Verdict>> = ask.asked().iter().map(Request::offers).collect();
        assert_eq!(offers[0], [Verdict::Once, Verdict::Deny]);
        assert!(matches!(&ask.asked()[0], Request::Path(p) if p.once_only && p.folder.is_none()));
        assert_eq!(offers[2], [Verdict::Once, Verdict::Session, Verdict::Always, Verdict::Deny]);
    }

    #[test]
    fn a_folder_is_only_taken_if_it_is_the_one_that_would_have_been_offered() {
        let (_, file, _) = setup("folder");
        let ask = |folder: &Path| PathAsk {
            tool: "read".into(),
            access: Access::Read,
            paths: vec![file.display().to_string()],
            folder: Some(folder.display().to_string()),
            detail: String::new(),
            rerun: false,
            ahead: false,
            once_only: false,
        };
        let d = Decision { verdict: Verdict::Session, folder: true };
        let real = file.parent().unwrap();
        assert_eq!(Perms::granted(&ask(real), d), [real.to_path_buf()]);
        // A request that names some other folder gets the path itself.
        assert_eq!(Perms::granted(&ask(Path::new("/")), d), std::slice::from_ref(&file));
    }
}
