//! The path questions a tool puts to `Perms`: a file tool wanting a path the
//! sandbox refuses, and a shell command naming some. Enforces hard invariants
//! (construct home, protected host roots, secret files) first, then explicit
//! `[permissions]` rules, then `auto` mode's benign outside-read relaxation,
//! before falling back to an interactive prompt (#451).

use super::super::grants::{folder_for, in_construct_home, never_offered};
use super::super::rules::RuleOutcome;
use super::super::{Access, PathAsk, Verdict};
use super::Perms;
use super::tier2::Tier2;
use crate::config::PermissionMode;
use crate::event::Event;
use crate::sandbox::Policy;
use crate::sandbox::secret_files::{in_ssh_dir, ssh_approval};
use std::path::{Path, PathBuf};
use tokio::sync::watch;

/// Partition of outside-workspace read paths named by a shell command.
#[derive(Debug, Default)]
pub struct ShellReadSplit {
    pub auto_allowed: Vec<PathBuf>,
    pub ask: Vec<PathBuf>,
    pub denied: Vec<(PathBuf, String)>,
}

/// Whether `real` is `/` or `$HOME` (or an ancestor of `$HOME`): too broad to
/// auto-allow in `auto` mode.
fn is_broad_root(real: &Path) -> bool {
    if real == Path::new("/") {
        return true;
    }
    let home = std::env::var_os("HOME").map(|h| Policy::real(Path::new(&h)));
    home.is_some_and(|h| h.starts_with(real))
}

impl Perms {
    /// Let a file tool reach `path`, asking if the sandbox says no. The error
    /// is the model's: why, and who declined.
    pub async fn path(
        &self,
        tool: &str,
        access: Access,
        path: &Path,
        cancel: watch::Receiver<bool>,
    ) -> Result<(), String> {
        self.path_asked(tool, access, path, cancel).await.map(|_| ())
    }

    /// `path`, saying what the user approved: the real path when the sandbox
    /// said no and the user (or policy rule / `auto` mode) said yes, None when
    /// the policy already allowed it.
    pub async fn path_asked(
        &self,
        tool: &str,
        access: Access,
        path: &Path,
        cancel: watch::Receiver<bool>,
    ) -> Result<Option<PathBuf>, String> {
        let policy = self.policy();
        let denied = match access {
            Access::Read => policy.check_read(path),
            Access::Write => policy.check_write(path),
        };
        let Err(msg) = denied else { return Ok(None) };
        let real = Policy::real(path);
        let ssh = in_ssh_dir(&real);
        if policy.is_secret_denied(path) && !ssh {
            return Err(msg);
        }
        if in_construct_home(&real) {
            let t = &self.tools;
            let names: Vec<&str> =
                [t.skill_view, t.skill_manage, t.memory, t.journal_query].into_iter().flatten().collect();
            let settings = super::super::settings(t, &self.paths.home);
            let why = match names.split_last() {
                Some((last, rest)) if !rest.is_empty() => format!(
                    "{msg} That is construct's own home: use the {} and {last} tools for what lives there.",
                    rest.join(", ")
                ),
                Some((only, _)) => {
                    format!("{msg} That is construct's own home: use the {only} tool for what lives there.")
                }
                None => format!("{msg} That is construct's own home, which no tool in this build reaches."),
            };
            return Err(format!("{why}{settings}"));
        }
        if never_offered(&real) {
            return Err(format!("{msg} That place is protected; only a path typed into config.toml opens it."));
        }
        let (mut source, mut reason) = (None, None);
        // `~/.ssh` is offered only through the explicit prompt below: no rule,
        // `auto` mode, or classifier may open it without the user's answer.
        let rule = self.rules.lock().unwrap_or_else(|e| e.into_inner()).check_path(access, &real);
        if !ssh && let Some((outcome, rule)) = rule {
            match outcome {
                RuleOutcome::Deny => {
                    self.record(Event::Access {
                        agent: String::new(),
                        tool: tool.into(),
                        access: access.word().into(),
                        paths: vec![real.display().to_string()],
                        decision: "auto_deny".into(),
                        source: Some(outcome.source().into()),
                        reason: Some(rule.clone()),
                    });
                    return Err(format!("{msg} Denied by [permissions] rule ({rule})."));
                }
                RuleOutcome::Allow => {
                    self.record(Event::Access {
                        agent: String::new(),
                        tool: tool.into(),
                        access: access.word().into(),
                        paths: vec![real.display().to_string()],
                        decision: "auto_allow".into(),
                        source: Some(outcome.source().into()),
                        reason: Some(rule),
                    });
                    return Ok(Some(real));
                }
                RuleOutcome::Ask => {
                    source = Some(outcome.source().into());
                    reason = Some(rule);
                }
            }
        } else if !ssh && self.mode() == PermissionMode::Auto && access == Access::Read && !is_broad_root(&real) {
            self.record(Event::Access {
                agent: String::new(),
                tool: tool.into(),
                access: access.word().into(),
                paths: vec![real.display().to_string()],
                decision: "auto_allow".into(),
                source: Some("auto_mode".into()),
                reason: Some("benign outside read".into()),
            });
            return Ok(Some(real));
        }

        let real_s = real.display().to_string();
        let broad = is_broad_root(&real);
        let shadow_ctx = (!broad && !ssh).then(|| {
            self.action_context(
                tool,
                &format!("{} {real_s}", access.word()),
                vec![real_s.clone()],
                None,
                &format!("outside {}", access.word()),
            )
        });
        let mut escalated = false;
        if let Some(ctx) = shadow_ctx.as_ref() {
            match self.classify_bucket3(ctx, source.is_none()).await {
                Tier2::Skip => {}
                Tier2::AutoAllow { source: s, reason: r } => {
                    self.record(Event::Access {
                        agent: String::new(),
                        tool: tool.into(),
                        access: access.word().into(),
                        paths: vec![real_s],
                        decision: "auto_allow".into(),
                        source: Some(s),
                        reason: Some(r),
                    });
                    return Ok(Some(real));
                }
                Tier2::FailClosed { source: s, reason: r, escalated: esc } => {
                    source = Some(s);
                    reason = Some(r);
                    escalated = esc;
                }
            }
        }

        let req = PathAsk {
            tool: tool.into(),
            access,
            folder: folder_for(&real).map(|f| f.display().to_string()),
            paths: vec![real_s.clone()],
            detail: String::new(),
            rerun: false,
            ahead: false,
            once_only: false,
        };
        let asked = self.ask_paths(req, source.clone(), reason.clone(), cancel).await;
        if let Some(ctx) = shadow_ctx {
            let verdict = asked.as_ref().map_or("headless_deny", |(v, _)| v.word());
            self.spawn_shadow(ctx, verdict);
        }
        match asked {
            Some((v, _)) if v.allows() => Ok(Some(real)),
            Some((Verdict::Deny, _)) => Err(format!("{msg} The user was asked and declined.")),
            None if escalated => {
                self.record(Event::Access {
                    agent: String::new(),
                    tool: tool.into(),
                    access: access.word().into(),
                    paths: vec![real_s],
                    decision: "escalated".into(),
                    source,
                    reason: reason.clone(),
                });
                Err(format!("{msg} {}. Stop retrying and ask the user.", reason.unwrap_or_default()))
            }
            _ => Err(msg),
        }
    }

    /// Partition outside-workspace read paths named by a shell command into
    /// rule/auto-allowed, prompt-needed, and rule-denied buckets (#451).
    pub fn partition_shell_reads(&self, paths: Vec<PathBuf>) -> ShellReadSplit {
        let mut out = ShellReadSplit::default();
        let mode = self.mode();
        let policy = self.policy();
        for p in paths {
            let real = Policy::real(&p);
            let ssh = in_ssh_dir(&p) || in_ssh_dir(&real);
            if never_offered(&real) || in_construct_home(&real) || (policy.is_secret_denied(&p) && !ssh) {
                continue;
            }
            if ssh {
                let place = ssh_approval(&p).or_else(|| ssh_approval(&real)).unwrap_or(real);
                if !out.ask.contains(&place) {
                    out.ask.push(place);
                }
                continue;
            }
            let rule = self.rules.lock().unwrap_or_else(|e| e.into_inner()).check_path(Access::Read, &real);
            if let Some((outcome, rule)) = rule {
                match outcome {
                    RuleOutcome::Deny => {
                        self.record(Event::Access {
                            agent: String::new(),
                            tool: self.tools.shell.into(),
                            access: Access::Read.word().into(),
                            paths: vec![real.display().to_string()],
                            decision: "auto_deny".into(),
                            source: Some(outcome.source().into()),
                            reason: Some(rule.clone()),
                        });
                        out.denied.push((real, rule));
                    }
                    RuleOutcome::Allow => {
                        self.record(Event::Access {
                            agent: String::new(),
                            tool: self.tools.shell.into(),
                            access: Access::Read.word().into(),
                            paths: vec![real.display().to_string()],
                            decision: "auto_allow".into(),
                            source: Some(outcome.source().into()),
                            reason: Some(rule),
                        });
                        out.auto_allowed.push(real);
                    }
                    RuleOutcome::Ask => out.ask.push(real),
                }
            } else if mode == PermissionMode::Auto && !is_broad_root(&real) {
                self.record(Event::Access {
                    agent: String::new(),
                    tool: self.tools.shell.into(),
                    access: Access::Read.word().into(),
                    paths: vec![real.display().to_string()],
                    decision: "auto_allow".into(),
                    source: Some("auto_mode".into()),
                    reason: Some("benign outside read".into()),
                });
                out.auto_allowed.push(real);
            } else {
                out.ask.push(real);
            }
        }
        out
    }

    /// A shell command names paths outside the policy (`ahead`: before it
    /// runs), or failed on them: ask whether to run it with them. The paths to
    /// add to this one run, if yes.
    pub async fn shell(
        &self,
        command: &str,
        access: Access,
        paths: Vec<PathBuf>,
        ahead: bool,
        cancel: watch::Receiver<bool>,
    ) -> Option<Vec<PathBuf>> {
        let req = PathAsk {
            tool: self.tools.shell.into(),
            access,
            paths: paths.iter().map(|p| p.display().to_string()).collect(),
            folder: None,
            detail: command.to_string(),
            rerun: !ahead,
            ahead,
            once_only: false,
        };
        let (verdict, roots) = self.ask_paths(req, None, None, cancel).await?;
        verdict.allows().then_some(roots)
    }
}
