//! `/peer` command parsing and slash-palette rows for peers.
//!
//! The design choice: keeping command dispatch separate from `Peers`'s
//! rendering and key routing keeps both files focused on a single concern.

use super::{Act, Peers, Standing, Tile, lanes, tile, types::now};
use crate::theme;
use ratatui::style::Color;

impl Peers {
    /// Summary of every known peer for slash-palette `/peer <name>` completion.
    pub(crate) fn palette_rows(&self) -> Vec<(String, String)> {
        let at = now();
        self.rows
            .iter()
            .map(|r| {
                let mut desc = Tile::of(r, at).word().to_string();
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
    /// `/peer <name> --lane [<session>]`, `/peer <name> --cancel`; what to say.
    pub(crate) fn command(&mut self, arg: &str) -> Option<(Color, String)> {
        let (id, text) = arg.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((arg, ""));
        if self.acts.is_none() {
            return Some((theme::DIM, "no peers: this build has no hub".into()));
        }
        if id.is_empty() {
            let list = tile::lines(&self.rows, now(), self.focused_id());
            if list.is_empty() {
                let none = "no peers yet (is `construct hub` running? `construct hub invite <id>` adds one)";
                return Some((theme::DIM, none.into()));
            }
            let rows: Vec<String> = list.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect();
            let how = "ctrl+g switches · /peer <name> focuses · /peer <name> <prompt> sends · /peer <name> --model <model> switches · /peer <name> --lane lists lanes";
            return Some((theme::DIM, format!("peers:\n{}\n{how}", rows.join("\n"))));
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
        if text == "--cancel" {
            self.send(Act::Cancel { id: id.to_string(), session: None });
            return None;
        }
        if text.is_empty() {
            self.unhide_and_attach(id, None);
            return None;
        }
        if row.standing != Standing::Pinned {
            let state = Tile::of(row, now()).word();
            return Some((theme::YELLOW, format!("{id} is {state}: only a joined peer takes prompts")));
        }
        self.send(Act::Prompt { id: id.to_string(), session: None, text: text.to_string() });
        None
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
