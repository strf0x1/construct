//! The slash palette: typing `/` lists built-in commands and skills under the
//! input, narrowed with each keystroke, best match on top. The skill library
//! is read from disk whenever the query changes, so a skill written or edited
//! mid-session is in the list (and runnable) without a restart. After
//! `/model ` and a word the same list shows the models the picker would
//! (`Config::models`, then the endpoint's list), narrowed the same way.

use crate::help;
use crate::overlays::picker;
use crate::text;
use crate::theme;
use construct_core::config::Config;
use construct_core::models::short_tokens;
use construct_core::skills::Skill;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

/// Rows shown at once; the list scrolls to keep the selection in view.
pub(super) const MAX_ROWS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Command,
    Model,
    Peer,
}

pub(super) struct Item {
    /// What gets typed, slash included.
    name: String,
    arg: &'static str,
    about: String,
    skill: bool,
    kind: Kind,
}

impl Item {
    pub(super) fn is_arg(&self) -> bool {
        matches!(self.kind, Kind::Model | Kind::Peer)
    }

    /// Picking it completes the name and waits for more input instead of
    /// running it: skills (the request follows), commands with a required
    /// `<arg>`, models and peers (a second enter runs `/model <id>` or `/peer <id>`).
    pub(super) fn takes_input(&self) -> bool {
        self.skill || self.is_arg() || self.arg.starts_with('<')
    }

    /// What picking it puts in the input.
    pub(super) fn completion(&self) -> String {
        match self.kind {
            Kind::Model => format!("/model {}", self.name),
            Kind::Peer => format!("/peer {}", self.name),
            Kind::Command if self.takes_input() => format!("{} ", self.name),
            Kind::Command => self.name.clone(),
        }
    }
}

pub(super) struct Palette {
    /// The text after `/` the items were matched against.
    query: String,
    kind: Kind,
    items: Vec<Item>,
    selected: usize,
}

/// What the palette is asked for.
#[derive(Debug, PartialEq)]
pub(super) enum Query<'a> {
    /// A lone slash word (`/cre`).
    Command(&'a str),
    /// The id after `/model ` (`/model clau`).
    Model(&'a str),
    /// The peer name after `/peer ` (`/peer pi`).
    Peer(&'a str),
}

/// The query when `input` is a lone slash word or the one word after
/// `/model ` or `/peer `, else none: once another space or newline is typed
/// the user is writing the request.
pub(super) fn query(input: &str) -> Option<Query<'_>> {
    let q = input.strip_prefix('/')?;
    let word = |w: &str| !w.contains(char::is_whitespace);
    if let Some(id) = q.strip_prefix("model ") {
        // Bare `/model ` is the picker's: enter there opens it.
        return (!id.is_empty() && word(id)).then_some(Query::Model(id));
    }
    if let Some(id) = q.strip_prefix("peer ") {
        return (!id.is_empty() && word(id)).then_some(Query::Peer(id));
    }
    word(q).then_some(Query::Command(q))
}

/// Rows past this are left for a narrower query: each is resolved the way a
/// switch would resolve it, and a list that long is no help on screen.
const MODEL_ROWS: usize = 50;

/// Catalog models matching `q` (the user's `[models.*]` first among equals,
/// then the endpoint's list), best first, each with the window a switch to it
/// would plan against. Matching is the picker's, so the two agree.
pub(super) fn model_candidates(q: &str, cfg: &Config) -> Vec<Item> {
    let q = q.to_lowercase();
    let ids = cfg.catalog_ids();
    let mut hits: Vec<((u8, usize), &String)> = ids
        .iter()
        .filter_map(|id| {
            let e = cfg.lookup(id)?;
            let about = format!("{} {} {} {}", e.label, e.tags.join(" "), e.aliases.join(" "), e.description);
            text::score(&q, &id.to_lowercase(), &about).map(|s| (s, id))
        })
        .collect();
    hits.sort();
    hits.into_iter()
        .take(MODEL_ROWS)
        .map(|(_, id)| {
            let (window, label) = picker::model_summary(cfg, id);
            let label = if label.is_empty() { String::new() } else { format!("  {label}") };
            Item {
                name: id.clone(),
                arg: "",
                about: format!("{}{label}", short_tokens(window)),
                skill: false,
                kind: Kind::Model,
            }
        })
        .collect()
}

/// Peers matching `q` for `/peer <name>` completion.
pub(super) fn peer_candidates(q: &str, peers: &[(String, String)]) -> Vec<Item> {
    let q = q.to_lowercase();
    let mut hits: Vec<_> =
        peers.iter().filter_map(|p| text::score(&q, &p.0.to_lowercase(), &p.1).map(|s| (s, p))).collect();
    hits.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.0.cmp(&b.1.0)));
    hits.into_iter()
        .map(|(_, (id, desc))| Item { name: id.clone(), arg: "", about: desc.clone(), skill: false, kind: Kind::Peer })
        .collect()
}

/// Built-ins and skills matching `q`, best first. A skill whose name is a
/// built-in's is left out: the built-in wins (`/skills <name>` still runs it).
pub(super) fn candidates(q: &str, skills: &[Skill]) -> Vec<Item> {
    let q = q.to_lowercase();
    let builtins = help::COMMANDS.iter().map(|e| Item {
        name: e.name.to_string(),
        arg: e.arg,
        about: e.about.to_string(),
        skill: false,
        kind: Kind::Command,
    });
    let skills = skills.iter().filter(|s| !help::is_builtin(&s.name)).map(|s| Item {
        name: format!("/{}", s.name),
        arg: "",
        about: s.description.clone(),
        skill: true,
        kind: Kind::Command,
    });
    let mut scored: Vec<((u8, usize), Item)> = builtins
        .chain(skills)
        .filter_map(|i| text::score(&q, i.name.strip_prefix('/').unwrap_or(&i.name), &i.about).map(|s| (s, i)))
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.skill.cmp(&b.1.skill)).then(a.1.name.cmp(&b.1.name)));
    scored.into_iter().map(|(_, i)| i).collect()
}

impl Palette {
    pub(super) fn new(query: String, kind: Kind, items: Vec<Item>) -> Self {
        Self { query, kind, items, selected: 0 }
    }

    pub(super) fn matches(&self, query: &str, kind: Kind) -> bool {
        self.query == query && self.kind == kind
    }

    pub(super) fn selected(&self) -> Option<&Item> {
        self.items.get(self.selected)
    }

    pub(super) fn step(&mut self, down: bool) {
        let n = self.items.len().max(1);
        self.selected = if down { (self.selected + 1) % n } else { (self.selected + n - 1) % n };
    }

    /// At most `rows` (and `MAX_ROWS`) rows for a terminal `width`, scrolled
    /// to the selection: name column (commands and models in the accent
    /// color, skills green), then the description, dimmed and cut to fit.
    pub(super) fn lines(&self, width: usize, rows: usize) -> Vec<Line<'static>> {
        let mut rows = rows.clamp(1, MAX_ROWS);
        // One row says how many more there are, so the list never just stops.
        let hint = self.items.len() > rows && rows > 1;
        if hint {
            rows -= 1;
        }
        let first = self.selected.saturating_sub(rows - 1);
        let shown = &self.items[first..self.items.len().min(first + rows)];
        let label = |i: &Item| i.name.width() + if i.arg.is_empty() { 0 } else { 1 + i.arg.width() };
        let col = shown.iter().map(label).max().unwrap_or(0).min(width / 2);
        let mut out: Vec<Line<'static>> = shown
            .iter()
            .enumerate()
            .map(|(n, i)| {
                let sel = first + n == self.selected;
                let color = if i.skill {
                    theme::GREEN
                } else if i.kind == Kind::Peer {
                    theme::CYAN
                } else {
                    theme::ACCENT
                };
                let mut name = Style::new().fg(color);
                if sel {
                    name = name.add_modifier(Modifier::BOLD);
                }
                let mut spans = vec![
                    Span::styled(if sel { "  ▸ " } else { "    " }, Style::new().fg(theme::ACCENT2)),
                    Span::styled(i.name.clone(), name),
                ];
                if !i.arg.is_empty() {
                    spans.push(Span::styled(format!(" {}", i.arg), Style::new().fg(theme::YELLOW)));
                }
                let pad = col.saturating_sub(label(i)) + 2;
                spans.push(Span::raw(" ".repeat(pad)));
                let kind = if i.skill { "skill · " } else { "" };
                let room = width.saturating_sub(4 + col + 2 + kind.width());
                spans.push(Span::styled(kind, theme::faint()));
                spans.push(Span::styled(text::fit(&i.about, room), theme::dim()));
                Line::from(spans)
            })
            .collect();
        if hint {
            let hidden = self.items.len() - shown.len();
            out.push(Line::from(Span::styled(format!("    … {hidden} more (↑↓ to scroll)"), theme::faint())));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use construct_core::models::ModelEntry;

    fn skill(name: &str, description: &str) -> Skill {
        Skill { name: name.into(), description: description.into(), dir: Default::default() }
    }

    fn names(q: &str, skills: &[Skill]) -> Vec<String> {
        candidates(q, skills).into_iter().map(|i| i.name).collect()
    }

    #[test]
    fn prefix_beats_substring_beats_letters_beats_description() {
        let lib = [
            skill("create-verification", "build a verification skill"),
            skill("recreate-db", "drop and rebuild the db"),
            skill("cargo-release", "publish a crate"),
            skill("notes", "create meeting notes"),
        ];
        let got = names("cre", &lib);
        assert_eq!(got[0], "/create-verification");
        let pos = |n: &str| got.iter().position(|g| g == n).unwrap();
        assert!(pos("/recreate-db") < pos("/cargo-release"), "{got:?}");
        assert!(pos("/cargo-release") < pos("/notes"), "{got:?}");
    }

    #[test]
    fn empty_query_lists_builtins_then_skills_and_builtins_win_a_name() {
        let lib = [skill("help", "a skill named like a command"), skill("deploy", "ship it")];
        let got = names("", &lib);
        assert_eq!(got.iter().filter(|n| *n == "/help").count(), 1);
        assert_eq!(got.last().map(String::as_str), Some("/deploy"));
        assert!(candidates("", &lib).iter().any(|i| i.name == "/help" && !i.skill));
    }

    #[test]
    fn query_stops_at_whitespace() {
        assert_eq!(query("/cre"), Some(Query::Command("cre")));
        assert_eq!(query("/"), Some(Query::Command("")));
        assert_eq!(query("/create-verification do it"), None);
        assert_eq!(query("hello"), None);
    }

    #[test]
    fn model_query_is_the_one_word_after_model() {
        assert_eq!(query("/model "), None);
        assert_eq!(query("/model mock/sm"), Some(Query::Model("mock/sm")));
        assert_eq!(query("/model mock/small now"), None);
        assert_eq!(query("/model  mock"), None);
        assert_eq!(query("/models sm"), None);
        assert_eq!(query("/modelx"), Some(Query::Command("modelx")));
    }

    fn catalog() -> Config {
        let mut c: Config = toml::from_str(
            r#"
            model = "mine/local"
            [models."mine/local"]
            label = "My local"
            context_window = 8000
            "#,
        )
        .unwrap();
        for (id, window) in [("mock/small", 32768), ("mock/large", 1_000_000), ("other/the-mock/clone", 8000)] {
            let e = ModelEntry { label: id.into(), context_window: Some(window), ..Default::default() };
            c.discovered.insert(id.into(), e);
        }
        c.select_model("mine/local").unwrap();
        c
    }

    #[test]
    fn models_narrow_like_the_picker_and_carry_their_window() {
        let cfg = catalog();
        let got = model_candidates("mock/", &cfg);
        let ids: Vec<&str> = got.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(ids, ["mock/large", "mock/small", "other/the-mock/clone"]);
        let small = &got[1];
        assert!(small.kind == Kind::Model && !small.skill && small.arg.is_empty());
        assert!(small.about.starts_with("32.8k"), "{}", small.about);
        assert_eq!(small.completion(), "/model mock/small");
        assert!(small.takes_input());
        // the user's own entries are in it, with their label
        let mine = model_candidates("local", &cfg);
        assert_eq!(mine.len(), 1);
        assert_eq!((mine[0].name.as_str(), mine[0].about.as_str()), ("mine/local", "8k  My local"));
        assert!(model_candidates("zzz", &cfg).is_empty());
        assert!(model_candidates("mock/", &Config::default()).is_empty());
    }

    #[test]
    fn commands_complete_with_a_space_only_when_they_take_input() {
        let got = candidates("", &[skill("deploy", "ship it")]);
        let of = |n: &str| got.iter().find(|i| i.name == n).unwrap().completion();
        assert_eq!(of("/deploy"), "/deploy ");
        assert_eq!(of("/model"), "/model");
        assert_eq!(of("/help"), "/help");
    }

    #[test]
    fn rows_fit_the_width_and_mark_the_selection() {
        let lib = [skill("create-verification", &"long description ".repeat(20))];
        let mut p = Palette::new(String::new(), Kind::Command, candidates("", &lib));
        p.step(false);
        let lines = p.lines(60, 20);
        assert!(lines.len() <= MAX_ROWS);
        assert!(p.lines(60, 3).last().is_some_and(|l| l.spans[0].content.contains("more")));
        for l in &lines {
            assert!(l.spans.iter().map(|s| s.content.width()).sum::<usize>() <= 60, "{l:?}");
        }
        let text: String = lines.iter().rev().nth(1).unwrap().spans.iter().map(|s| s.content.to_string()).collect();
        assert!(text.contains("▸ /create-verification"), "{text}");
    }

    #[test]
    fn peer_query_completes_peer_names() {
        assert_eq!(query("/peer "), None);
        assert_eq!(query("/peer pi"), Some(Query::Peer("pi")));
        assert_eq!(query("/peer pi hi"), None);
        let peers = vec![("pi".into(), "online".into()), ("mac-mini".into(), "working".into())];
        let got = peer_candidates("pi", &peers);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].completion(), "/peer pi");
        assert!(got[0].is_arg());
    }
}
