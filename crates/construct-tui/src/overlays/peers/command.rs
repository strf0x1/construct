//! `/peer` command parsing and slash-palette rows for peers.
//!
//! The design choice: keeping command dispatch separate from `Peers`'s
//! rendering and key routing keeps both files focused on a single concern.

use super::{Act, ModelTarget, Peers, Standing, hub, lanes, tile, types::now};
use crate::theme;
use construct_core::config::Llm;
use construct_core::hub_state::HubAction;
use ratatui::style::Color;

impl Peers {
    /// Summary of every known peer for slash-palette `/peer <name>` completion.
    pub(crate) fn palette_rows(&self) -> Vec<(String, String)> {
        let at = now();
        self.rows
            .iter()
            .map(|r| {
                let mut desc = tile::display(r, at).word().to_string();
                if let Some((m, set)) = &r.model {
                    let short = m.rsplit('/').next().unwrap_or(m);
                    desc.push_str(&format!(" · {short}{}", if *set { " (hub)" } else { "" }));
                }
                if !r.lanes.is_empty() {
                    desc.push_str(&format!(" · {} lanes", r.lanes.len()));
                }
                (r.id.clone(), desc)
            })
            .collect()
    }

    /// `/peer`, `/peer <name>`, `/peer <name> <prompt>`,
    /// `/peer <name> --model [<selector> | --clear]`,
    /// `/peer <name> --lane [<session>]`, `/peer <name> --new`,
    /// `/peer <name> --cancel`; what to say.
    pub(crate) fn command(&mut self, arg: &str) -> Option<(Color, String)> {
        let (id, text) = arg.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((arg, ""));
        if self.acts.is_none() {
            return Some((theme::DIM, "no peers: this build has no hub".into()));
        }
        if id == "start" && text.is_empty() {
            return self.start_command();
        }
        if id.is_empty() {
            let hub_info = hub::summary(&self.hub, self.rows.len(), now());
            let list = tile::lines(&self.rows, now(), self.focused_id());
            if list.is_empty() {
                if let Some(info) = hub_info {
                    return Some((theme::DIM, info));
                }
                let none = "no peers yet (is `construct hub` running? `construct hub invite <id>` adds one)";
                return Some((theme::DIM, none.into()));
            }
            let rows: Vec<String> = list.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect();
            let how = "ctrl+g switches · /peer <name> focuses · /peer <name> <prompt> sends · /peer <name> --model <model> switches · /peer <name> --lane lists lanes";
            let head = hub_info.map(|h| format!("{h}\n")).unwrap_or_default();
            return Some((theme::DIM, format!("{head}peers:\n{}\n{how}", rows.join("\n"))));
        }
        let Some(row) = self.row(id) else {
            return Some((theme::YELLOW, format!("no peer {id} — /peer lists them")));
        };
        if let Some(rest) = text.strip_prefix("--model").filter(|r| r.is_empty() || r.starts_with(' ')) {
            return self.model_command(id, rest.trim());
        }
        if let Some(rest) = text.strip_prefix("--lane").filter(|r| r.is_empty() || r.starts_with(' ')) {
            return self.lane_command(id, rest.trim());
        }
        if text == "--new" {
            if let Some(warn) = self.unavailable() {
                return Some(warn);
            }
            self.send(Act::New { id: id.to_string() });
            return None;
        }
        if text == "--cancel" {
            if let Some(warn) = self.unavailable() {
                return Some(warn);
            }
            self.send(Act::Cancel { id: id.to_string(), session: None });
            return None;
        }
        if text.is_empty() {
            self.unhide_and_attach(id, None);
            return None;
        }
        if row.standing != Standing::Pinned {
            let state = tile::display(row, now()).word();
            return Some((theme::YELLOW, format!("{id} is {state}: only a joined peer takes prompts")));
        }
        if let Some(warn) = self.unavailable() {
            return Some(warn);
        }
        self.send(Act::Prompt { id: id.to_string(), session: None, text: text.to_string() });
        None
    }

    fn start_command(&mut self) -> Option<(Color, String)> {
        if self.hub.state.control_reachable() {
            return Some((theme::DIM, "hub is already running".into()));
        }
        match self.hub.action {
            Some(HubAction::StartService) => {
                self.send(Act::StartHub);
                None
            }
            Some(HubAction::InstallService) | Some(HubAction::StartForeground) => Some((
                theme::YELLOW,
                "no hub service is installed; install it with `construct hub --install --listen <address>` or run `construct hub`".into(),
            )),
            Some(HubAction::FixIdentity) => Some((
                theme::YELLOW,
                "restore the installed hub.key from backup or remove the service with `construct hub --uninstall`".into(),
            )),
            Some(HubAction::CheckSocket) => {
                Some((theme::YELLOW, "check the control socket permissions and `construct hub status`".into()))
            }
            _ => Some((theme::DIM, "no hub service to start".into())),
        }
    }

    fn lane_command(&mut self, id: &str, arg: &str) -> Option<(Color, String)> {
        let row = self.row(id)?;
        if arg.is_empty() {
            return Some((theme::DIM, lanes::list(row)));
        }
        match lanes::find(row, arg) {
            Ok(lane) => {
                self.unhide_and_attach(id, Some(lane));
                None
            }
            Err(why) => Some((theme::YELLOW, why)),
        }
    }

    /// Validate and describe the focused peer as a model-override target (#514).
    /// Returns `None` when not focused on any peer; `Some(Err(..))` with a
    /// warning when the peer cannot take a hub override (e.g. `llm = "local"`).
    pub(crate) fn focused_model_target(&self) -> Option<Result<ModelTarget, (Color, String)>> {
        let id = self.focused_id()?;
        if self.acts.is_none() {
            return Some(Err((theme::DIM, "no peers: this build has no hub".into())));
        }
        let Some(row) = self.row(id) else {
            return Some(Err((theme::YELLOW, format!("{id} is no longer listed by the hub"))));
        };
        if let Some(warn) = self.unavailable() {
            return Some(Err(warn));
        }
        if row.standing == Standing::Revoked {
            return Some(Err((theme::YELLOW, format!("{id} is revoked"))));
        }
        if row.llm_mode == Some(Llm::Local) {
            return Some(Err((theme::YELLOW, local_llm_warning(id, false))));
        }
        let (current, override_set) = row.model.as_ref().map_or((None, false), |(m, s)| (Some(m.clone()), *s));
        Some(Ok(ModelTarget { id: id.to_string(), current, override_set }))
    }

    /// Set or clear a peer's hub model override (for focused `/model` and picker).
    pub(crate) fn set_model(&self, id: &str, model: Option<String>) -> Option<(Color, String)> {
        if self.acts.is_none() {
            return Some((theme::DIM, "no peers: this build has no hub".into()));
        }
        let Some(row) = self.row(id) else {
            return Some((theme::YELLOW, format!("{id} is no longer listed by the hub")));
        };
        if let Some(warn) = self.unavailable() {
            return Some(warn);
        }
        if row.standing == Standing::Revoked {
            return Some((theme::YELLOW, format!("{id} is revoked")));
        }
        let has_override = row.model.as_ref().is_some_and(|(_, set)| *set);
        if row.llm_mode == Some(Llm::Local) && !(model.is_none() && has_override) {
            return Some((theme::YELLOW, local_llm_warning(id, model.is_none())));
        }
        self.send(Act::Model { id: id.to_string(), model });
        None
    }

    fn model_command(&self, id: &str, arg: &str) -> Option<(Color, String)> {
        let row = self.row(id)?;
        match arg {
            "" => {
                let shown = match &row.model {
                    Some((m, true)) => format!("{id}: {m}, set at the hub · /peer {id} --model --clear goes back"),
                    Some((m, false)) => format!("{id}: {m}, its own"),
                    None => format!("{id}: its own model (no model call through the hub yet)"),
                };
                Some((theme::DIM, shown))
            }
            _ if row.standing == Standing::Revoked => Some((theme::YELLOW, format!("{id} is revoked"))),
            _ if self.unavailable().is_some() => self.unavailable(),
            "--clear" => {
                self.send(Act::Model { id: id.to_string(), model: None });
                None
            }
            m => {
                self.send(Act::Model { id: id.to_string(), model: Some(m.to_string()) });
                None
            }
        }
    }
}

fn local_llm_warning(id: &str, clearing: bool) -> String {
    if clearing {
        format!("{id} runs llm = \"local\" and has no hub model override to clear")
    } else {
        format!(
            "{id} runs llm = \"local\" (its own endpoint/key); hub model overrides only apply to llm = \"hub\" peers — use /local or esc to change the hub's model"
        )
    }
}
