//! Slash command dispatch. A `/name` that isn't a built-in runs the skill of
//! that name; built-ins win a clash. Session changes are acknowledged by the
//! worker before the UI replaces any active state.

use super::listing::{self, effort_label};
use super::{App, clip};
use crate::help;
use crate::overlays::picker::Picker;
use crate::overlays::sessions::Browser;
use crate::theme;
use crate::transcript::Item;
use crate::worker::Cmd;
use construct_core::config::{Effort, Paths, PermissionMode, ReasoningMode};
use ratatui::style::Color;
use tokio::sync::mpsc;

impl App {
    pub(super) fn slash(&mut self, rest: &str, cmd: &mpsc::UnboundedSender<Cmd>) -> bool {
        let (name, arg) = rest.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((rest, ""));
        match name {
            "quit" | "exit" | "q" => return true,
            "resume" => {
                if self.switch_blocked() {
                    return false;
                }
                if arg.is_empty() {
                    match Paths::resolve().and_then(|paths| Ok((paths, std::env::current_dir()?))) {
                        Ok((paths, cwd)) => {
                            self.browser = Some(Browser::open(paths, cwd, self.session.clone(), false));
                        }
                        Err(e) => {
                            self.transcript.push(Item::Notice(theme::RED, format!("Could not list sessions: {e:#}")));
                        }
                    }
                } else if arg != self.session {
                    self.turn.switch();
                    let _ = cmd.send(Cmd::Resume(Some(arg.to_string())));
                }
            }
            "rename" => {
                if arg.is_empty() {
                    self.transcript.push(Item::Notice(theme::YELLOW, "usage: /rename <non-empty title>".into()));
                } else {
                    let _ = cmd.send(Cmd::Rename(arg.to_string()));
                }
            }
            // Focused on a peer, `/new` resets that peer's session instead of
            // the local one, so a peer session does not run forever (#540).
            "new" | "clear" if self.peers.focused().is_some() => {
                if let Some((color, text)) = self.peers.new_focused() {
                    self.notify_peer(color, text);
                }
            }
            "new" | "clear" => {
                if self.switch_blocked() {
                    return false;
                }
                self.turn.switch();
                let _ = cmd.send(Cmd::New);
            }
            // The notice and the new limits come back as an `Event::Model` once
            // the agent has switched (or an error if it could not). When focused
            // on a peer, targets that peer's hub override instead (#514).
            "model" => {
                if self.peers.focused().is_some() {
                    self.focused_model(arg);
                } else if !arg.is_empty() {
                    let _ = cmd.send(Cmd::Model(arg.to_string()));
                } else {
                    match Picker::open(&self.cfg) {
                        Some(p) => self.picker = Some(p),
                        None => {
                            let file = Paths::resolve().map(|p| p.models().display().to_string()).unwrap_or_default();
                            self.transcript.push(Item::Notice(
                                theme::DIM,
                                format!(
                                    "no models in the catalog yet: add [models.\"<id>\"] entries (label, context_window, max_tokens) to {file}, or switch by id with /model <id>\nrunning: {}",
                                    self.cfg.model
                                ),
                            ));
                        }
                    }
                }
            }
            // Like `/model`, the change comes back as an `Event::Model`.
            "effort" => match Effort::ALL.into_iter().find(|e| e.name() == arg) {
                Some(e) if e == self.effort => {
                    let now = effort_label(e);
                    self.transcript.push(Item::Notice(theme::DIM, format!("reasoning effort is already {now}")));
                }
                Some(e) => {
                    let _ = cmd.send(Cmd::Effort(e));
                }
                None => {
                    let names = Effort::ALL.map(Effort::name).join("|");
                    let (color, now) = if arg.is_empty() {
                        (theme::DIM, effort_label(self.effort))
                    } else {
                        (theme::YELLOW, format!("not a level: {arg}"))
                    };
                    self.transcript
                        .push(Item::Notice(color, format!("reasoning effort: {now}\nusage: /effort {names}")));
                }
            },
            // Reasoning visibility (#522): bare toggles hide/show, a level
            // sets it; alt-t is the key for the bare form.
            "thinking" => match arg {
                "" => {
                    let (color, msg) = self.toggle_reasoning();
                    self.transcript.push(Item::Notice(color, msg));
                }
                name => match ReasoningMode::parse(name) {
                    Some(m) if m == self.transcript.reasoning() => {
                        self.transcript.push(Item::Notice(theme::DIM, format!("reasoning is already {}", m.name())));
                    }
                    Some(m) => {
                        self.transcript.set_reasoning(m);
                        self.transcript.push(Item::Notice(theme::ACCENT2, format!("reasoning → {}", m.name())));
                    }
                    None => {
                        let names = ReasoningMode::ALL.map(|m| m.name()).join("|");
                        self.transcript
                            .push(Item::Notice(theme::YELLOW, format!("not a mode: {arg}\nusage: /thinking {names}")));
                    }
                },
            },
            "mode" => match PermissionMode::ALL.into_iter().find(|m| m.name() == arg) {
                Some(m) if m == self.permission_mode => {
                    self.transcript.push(Item::Notice(theme::DIM, format!("permission mode is already {}", m.name())));
                }
                Some(m) => {
                    let _ = cmd.send(Cmd::Mode(m));
                }
                None => {
                    let names = PermissionMode::ALL.map(PermissionMode::name).join("|");
                    let (color, now) = if arg.is_empty() {
                        (theme::DIM, self.permission_mode.name().to_string())
                    } else {
                        (theme::YELLOW, format!("not a mode: {arg}"))
                    };
                    self.transcript.push(Item::Notice(color, format!("permission mode: {now}\nusage: /mode {names}")));
                }
            },
            "files" => self.open_files(),
            "models" => {
                if self.peers.focused().is_some() {
                    self.open_peer_picker(arg, true);
                } else {
                    self.transcript.push(listing::models_for(&self.cfg, arg));
                }
            }
            "learn" => {
                let _ = cmd.send(Cmd::LearnNow);
            }
            "memory" => {
                let sections = Paths::resolve()
                    .map(|p| {
                        construct_core::memory::Store::new(&p, &self.cfg.memory)
                            .with_project(&p, &std::env::current_dir().unwrap_or_default())
                            .sections()
                    })
                    .unwrap_or_default();
                if sections.is_empty() {
                    self.transcript.push(Item::Notice(theme::DIM, "memory is empty".into()));
                } else {
                    self.transcript.push(listing::memory(sections));
                }
            }
            "skills" if !arg.is_empty() => {
                let (skill, text) = arg.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((arg, ""));
                self.run_skill(skill, text, rest, cmd);
            }
            "skills" => {
                let list = self.skills();
                if list.is_empty() {
                    self.transcript.push(Item::Notice(
                        theme::DIM,
                        "no skills yet; the learning pass writes them as you work".into(),
                    ));
                } else {
                    self.transcript.push(listing::skills(&list));
                }
            }
            "status" => match self.status_rows() {
                Ok(rows) => self.transcript.push(listing::status(&rows)),
                Err(why) => self.transcript.push(Item::Notice(theme::DIM, why)),
            },
            "rail" => self.rail_command(arg),
            "copy" => self.copy(arg),
            "peer" => {
                if let Some((color, text)) = self.peers.command(arg) {
                    if self.peers.focused().is_some() {
                        self.peers.push_focused(Item::Notice(color, text.clone()));
                        self.toast = Some((text.clone(), color, std::time::Instant::now()));
                    }
                    self.transcript.push(Item::Notice(color, text));
                }
            }
            "back" | "local" if self.peers.focused().is_some() => {
                self.peers.detach();
            }
            "cancel" if self.peers.focused().is_some() => {
                if let Some((color, text)) = self.peers.cancel_focused() {
                    self.toast = Some((text, color, std::time::Instant::now()));
                }
            }
            "setup" => self.open_setup(),
            "prompt" => self.open_prompt(),
            "help" | "?" => {
                let skills = self.skills();
                self.transcript.push(Item::Help(help::skill_rows(&skills)));
            }
            other => self.run_skill(other, arg, rest, cmd),
        }
        false
    }

    /// alt-t and bare `/thinking`: hide reasoning, or bring it back at the
    /// level the config asks for (#522). Returns the line to toast or post.
    pub(super) fn toggle_reasoning(&mut self) -> (Color, String) {
        let now = self.transcript.reasoning();
        let next = if now == ReasoningMode::Hidden {
            let back = self.cfg.tui.reasoning;
            if back == ReasoningMode::Hidden { ReasoningMode::Summary } else { back }
        } else {
            ReasoningMode::Hidden
        };
        self.transcript.set_reasoning(next);
        let msg = if next == ReasoningMode::Hidden {
            "reasoning hidden".into()
        } else {
            format!("reasoning visible ({})", next.name())
        };
        (theme::ACCENT2, msg)
    }

    /// Show a peer-scoped notice in the focused view (and toast) rather than
    /// the hidden local transcript; falls back to local transcript when detached.
    pub(super) fn notify_peer(&mut self, color: ratatui::style::Color, text: String) {
        if self.peers.focused().is_some() {
            self.peers.push_focused(Item::Notice(color, text.clone()));
            self.toast = Some((text, color, std::time::Instant::now()));
        } else {
            self.transcript.push(Item::Notice(color, text));
        }
    }

    /// `/model [id | --clear]` while focused on a peer (#514).
    fn focused_model(&mut self, arg: &str) {
        if arg.is_empty() {
            self.open_peer_picker("", false);
            return;
        }
        let Some(id) = self.peers.focused().map(|f| f.id.to_string()) else { return };
        let model = (arg != "--clear").then(|| arg.to_string());
        if let Some((color, text)) = self.peers.set_model(&id, model) {
            self.notify_peer(color, text);
        }
    }

    fn open_peer_picker(&mut self, query: &str, allow_listing: bool) {
        let Some(res) = self.peers.focused_model_target() else { return };
        let t = match res {
            Ok(t) => t,
            Err((color, text)) => return self.notify_peer(color, text),
        };
        if let Some(p) = Picker::open_for_peer(&self.cfg, t.id.clone(), t.current.clone(), t.override_set, query) {
            self.picker = Some(p);
            return;
        }
        if allow_listing {
            self.peers.push_focused(listing::models_for(&self.cfg, query));
            return;
        }
        let file = Paths::resolve().map(|p| p.models().display().to_string()).unwrap_or_default();
        let now = match (&t.current, t.override_set) {
            (Some(m), true) => format!("{m} (hub override; /model --clear goes back)"),
            (Some(m), false) => format!("{m} (its own)"),
            (None, _) => "its own model (no call through the hub yet)".into(),
        };
        let msg = format!(
            "no models in the catalog yet: add [models.\"<id>\"] entries to {file}, or set a hub override for {} with /model <id>\n{}: {now}",
            t.id, t.id
        );
        self.notify_peer(theme::DIM, msg);
    }

    /// `/<skill> text` (or `/skills <skill> text`): the line goes in the
    /// transcript as typed, and the agent runs a turn with the skill loaded.
    fn run_skill(&mut self, name: &str, text: &str, typed: &str, cmd: &mpsc::UnboundedSender<Cmd>) {
        if !name.starts_with("mcp:") && !self.skills().iter().any(|s| s.name == name) {
            self.transcript.push(Item::Notice(theme::YELLOW, format!("unknown command /{name} — try /help")));
            return;
        }
        self.turn.submit();
        self.transcript.push(Item::User(format!("/{typed}")));
        let _ = cmd.send(Cmd::Skill { name: name.to_string(), text: text.to_string(), original: format!("/{typed}") });
    }

    /// `/copy` puts the last assistant message on the clipboard; `/copy error` the
    /// last failed tool's output.
    fn copy(&mut self, arg: &str) {
        let (what, text) = match arg {
            "" => ("last reply", self.transcript.copy_text(false).map(str::to_string)),
            "error" => ("last tool error", self.transcript.copy_text(true).map(str::to_string)),
            "status" => ("status", self.status_rows().map(|rows| construct_core::journal::rows_text(&rows)).ok()),
            _ => {
                self.transcript.push(Item::Notice(theme::YELLOW, "usage: /copy · /copy error · /copy status".into()));
                return;
            }
        };
        match text.filter(|t| !t.trim().is_empty()) {
            None => self.transcript.push(Item::Notice(theme::YELLOW, format!("no {what} to copy"))),
            Some(t) => {
                let cut = clip::copy(&t);
                let note = if cut { ", cut to fit" } else { "" };
                self.transcript
                    .push(Item::Notice(theme::DIM, format!("copied {what} ({} chars{note})", t.chars().count())));
            }
        }
    }

    /// The `/status` rows, summed from this session's journal rows; `Err` is the
    /// sentence to show instead.
    fn status_rows(&self) -> Result<Vec<(&'static str, String)>, String> {
        let read = || -> anyhow::Result<Vec<(&'static str, String)>> {
            let paths = Paths::resolve()?;
            let file = construct_core::journal::path(&paths, &std::env::current_dir()?);
            let db = construct_core::journal::Journal::open(&file)?;
            let entries = db.since(&self.session, 0)?;
            let totals = construct_core::journal::Totals::of(&entries);
            Ok(construct_core::journal::status_rows(&self.session, &file, &self.cfg, &totals))
        };
        if self.session.is_empty() {
            return Err("session not started yet".to_string());
        }
        read().map_err(|e| format!("status unavailable: {e:#}"))
    }
}
