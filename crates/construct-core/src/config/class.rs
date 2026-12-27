//! What an agent's edit to `config.toml` may change by itself (#555, ADR
//! 0098). Every key path has a class: inert settings apply, grants (anything
//! that widens what the agent reaches) ask the user with the diff, and
//! locked ones (hub and peer wiring, webhook listeners, Deck's runtime, and
//! any protected place) are refused whatever the mode.
//!
//! A grant that loosens the sandbox or a refusal is marked `alone` (#581): it
//! is asked by itself, once or deny only, with a red effect line.
//!
//! The design choice: the classes are code beside the config types, and an
//! unlisted key is a grant (fails closed). A test walks every key path the
//! `Config` derive deserializes and fails on one this table does not name,
//! so a new field breaks CI until someone classifies it.

/// What one changed setting is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    /// Applied without asking.
    Inert,
    /// Widens access: written only if the user approves the diff. `alone`
    /// marks a loosening of the sandbox or a refusal, asked by itself, once
    /// or deny only (#581).
    Grant { alone: bool },
    /// The user's alone to change: refused with the reason.
    Locked,
}

impl Class {
    /// Whether this is a loosening asked on its own, once or deny only.
    pub fn alone(self) -> bool {
        matches!(self, Class::Grant { alone: true })
    }
}

/// A key's class by direction: what growing it is (setting a value, adding
/// a list item or a named entry) and what shrinking it is (removing one).
/// Direction matters for lists: dropping an allow entry narrows, dropping a
/// deny entry widens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyClass {
    pub add: Class,
    pub remove: Class,
}

const INERT: KeyClass = KeyClass { add: Class::Inert, remove: Class::Inert };
const GRANT: KeyClass = KeyClass { add: Class::Grant { alone: false }, remove: Class::Grant { alone: false } };
const ALONE: KeyClass = KeyClass { add: Class::Grant { alone: true }, remove: Class::Grant { alone: true } };
const LOCKED: KeyClass = KeyClass { add: Class::Locked, remove: Class::Locked };
/// Places, rules or servers allowed: adding one widens, removing one narrows.
const ALLOWS: KeyClass = KeyClass { add: Class::Grant { alone: false }, remove: Class::Inert };
/// Refusals: adding one narrows, removing one loosens and is asked on its own.
const DENIES: KeyClass = KeyClass { add: Class::Inert, remove: Class::Grant { alone: true } };
/// Things switched off: switching one back on widens.
const DISABLES: KeyClass = KeyClass { add: Class::Inert, remove: Class::Grant { alone: false } };

/// A key path the table doesn't reach: a grant both ways.
pub const UNKNOWN: KeyClass = GRANT;

/// Every key an edit compares, dotted. `*` is a name the user picks (an MCP
/// server, a provider); such an entry, and a list, is one unit whose own
/// keys are not listed.
const KEYS: &[(&str, KeyClass)] = &[
    // The endpoint and model. Where a secret is sent is checked apart from
    // this table (`config_edit::routes`): a new url for a key asks.
    ("base_url", INERT),
    ("api_key_secret", INERT),
    ("model", INERT),
    ("models.*", INERT),
    ("providers.*", INERT),
    ("headers.*", INERT),
    ("max_tokens", INERT),
    ("temperature", INERT),
    ("max_steps", INERT),
    ("max_repeats", INERT),
    ("verify_edits", INERT),
    ("context_window", INERT),
    ("provider.cache", INERT),
    ("provider.dialect", INERT),
    ("provider.extra_body.*", INERT),
    ("provider.first_byte_timeout", INERT),
    ("provider.idle_timeout", INERT),
    ("provider.min_p", INERT),
    ("provider.prefilled_think", INERT),
    ("provider.presence_penalty", INERT),
    ("provider.prompt_cache_key", INERT),
    ("provider.reasoning", INERT),
    ("provider.reasoning_effort", INERT),
    ("provider.reasoning_max_bytes", INERT),
    ("provider.salvage_tool_calls", INERT),
    ("provider.stream_usage", INERT),
    ("provider.template_thinking", INERT),
    ("provider.top_p", INERT),
    ("budget.requests", INERT),
    ("budget.tokens", INERT),
    ("budget.usd", INERT),
    ("budget.window", INERT),
    // Context, compaction, memory and learning.
    ("compaction.age_rounds", INERT),
    ("compaction.fork", INERT),
    ("compaction.keep_results", INERT),
    ("compaction.keep_rounds", INERT),
    ("compaction.model", INERT),
    ("compaction.reasoning_effort", INERT),
    ("compaction.target", INERT),
    ("compaction.threshold", INERT),
    ("context.optchat.concurrency", INERT),
    ("context.optchat.high", INERT),
    ("context.optchat.model", INERT),
    ("context.strategy", INERT),
    ("memory.memory_chars", INERT),
    ("memory.project_chars", INERT),
    ("memory.user_chars", INERT),
    ("learn.curator_every_days", INERT),
    ("learn.enabled", INERT),
    ("learn.memory_every_turns", INERT),
    ("learn.model", INERT),
    ("learn.script_tools", INERT),
    ("learn.skill_every_tool_calls", INERT),
    ("learn.strategy", INERT),
    ("jev.mode", INERT),
    ("jev.model", INERT),
    // Where TYPESAFE_API_KEY is sent.
    ("jev.url", GRANT),
    // Tools, jobs, scripts and the TUI.
    ("tools.codemode.mode", INERT),
    ("tools.disabled", DISABLES),
    ("tools.initial", INERT),
    ("tools.search_name", INERT),
    ("tools.shell.background_timeout", INERT),
    ("tools.web.search", INERT),
    ("jobs.limit", INERT),
    ("script.codemode.calls", INERT),
    ("script.codemode.memory_mb", INERT),
    ("script.codemode.output_kb", INERT),
    ("script.codemode.parallel", INERT),
    ("script.codemode.timeout", INERT),
    ("script.tools.calls", INERT),
    ("script.tools.memory_mb", INERT),
    ("script.tools.output_kb", INERT),
    ("script.tools.timeout", INERT),
    ("script.wakes.calls", INERT),
    ("script.wakes.memory_mb", INERT),
    ("script.wakes.output_kb", INERT),
    ("script.wakes.timeout", INERT),
    ("script.wakes.tool_time", INERT),
    ("tui.reasoning", INERT),
    ("wake.default_ttl", INERT),
    ("wake.idle_evict", INERT),
    ("wake.max_concurrent_turns", INERT),
    // A local webhook listener opens an inbound port; the operator's alone.
    ("wake.webhooks_listen", LOCKED),
    ("wake.webhooks.*", LOCKED),
    // A wake runs the agent with nobody at the keyboard.
    ("wakes", ALLOWS),
    // MCP servers: adding or changing one asks; removing one narrows.
    ("mcp.*", ALLOWS),
    // The sandbox: extra places widen; its switches loosen the boundary, so
    // each is asked on its own.
    ("sandbox.allow_env", ALLOWS),
    ("sandbox.allow_read", ALLOWS),
    ("sandbox.allow_write", ALLOWS),
    ("sandbox.deny_read", DENIES),
    ("sandbox.memory_max", INERT),
    ("sandbox.mode", ALONE),
    ("sandbox.fallback", ALONE),
    ("sandbox.network", ALONE),
    // Permissions.
    ("permissions.allow", ALLOWS),
    ("permissions.ask", DENIES),
    ("permissions.deny", DENIES),
    ("permissions.mode", ALONE),
    ("permissions.classifier", GRANT),
    ("permissions.classifier_max_denials", GRANT),
    // The GitHub broker.
    ("github.allow", ALLOWS),
    ("github.repos", ALLOWS),
    ("github.mode", GRANT),
    ("github.token", GRANT),
    // Hub and peer wiring, and what Deck's VM runtime sets.
    ("llm", LOCKED),
    ("hub.budget.requests", LOCKED),
    ("hub.budget.tokens", LOCKED),
    ("hub.budget.usd", LOCKED),
    ("hub.budget.window", LOCKED),
    ("hub.budgets.*", LOCKED),
    ("hub.webhooks.*", LOCKED),
    ("hub.webhooks_listen", LOCKED),
    ("deck.boundary_url", LOCKED),
    ("github_gateway", LOCKED),
];

/// Where a key path stands in the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// A unit with this class: compared whole.
    Unit(KeyClass),
    /// A table holding units: compared key by key.
    Table,
    /// Nothing the table names: compared whole, as `UNKNOWN`.
    Unknown,
}

/// Whether pattern segments `pat` match concrete keys `path` (`*` is any key).
fn matches(pat: &[&str], path: &[&str]) -> bool {
    pat.len() == path.len() && pat.iter().zip(path).all(|(p, k)| *p == "*" || p == k)
}

/// The class of `path` by direction: the longest table entry matching the
/// path or one of its ancestors. `None` when the table only classes its keys
/// one by one (a table unit).
pub fn class_for(path: &[&str]) -> Option<KeyClass> {
    let mut found: Option<(usize, KeyClass)> = None;
    for (key, class) in KEYS {
        let pat: Vec<&str> = key.split('.').collect();
        if let Some(prefix) = path.get(..pat.len())
            && matches(&pat, prefix)
            && found.is_none_or(|(len, _)| pat.len() > len)
        {
            found = Some((pat.len(), *class));
        }
    }
    found.map(|(_, class)| class)
}

/// Where `path` (concrete keys, `["mcp", "cua"]`) stands.
pub fn place(path: &[&str]) -> Place {
    let mut table = path.is_empty();
    for (key, class) in KEYS {
        let pat: Vec<&str> = key.split('.').collect();
        if matches(&pat, path) {
            return Place::Unit(*class);
        }
        table |= pat.len() > path.len() && matches(pat.get(..path.len()).unwrap_or_default(), path);
    }
    if table { Place::Table } else { Place::Unknown }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn schema() -> BTreeSet<String> {
        let (paths, done) = crate::config::schema::paths::<crate::config::Config>();
        assert_eq!(done, Ok(()), "the schema walk stopped early");
        paths
    }

    #[test]
    fn every_config_key_has_a_doc() {
        let (nodes, done) = crate::config::schema::nodes::<crate::config::Config>();
        assert_eq!(done, Ok(()), "the schema walk stopped early");
        let missing: Vec<&String> =
            nodes.keys().filter(|path| crate::config::schema::resolve(&nodes, path).is_none()).collect();
        assert!(missing.is_empty(), "give these config keys a `///` doc comment: {missing:?}");
    }

    #[test]
    fn every_config_key_has_a_class() {
        let paths = schema();
        let units: BTreeSet<&str> = KEYS.iter().map(|(k, _)| *k).collect();
        let covered = |p: &str| {
            let segs: Vec<&str> = p.split('.').collect();
            (1..=segs.len()).any(|n| units.contains(segs[..n].join(".").as_str()))
        };
        let has_children = |p: &str| paths.iter().any(|q| q.starts_with(&format!("{p}.")));
        let missing: Vec<&String> = paths.iter().filter(|p| !has_children(p) && !covered(p)).collect();
        assert!(missing.is_empty(), "give these config keys a class in config/class.rs: {missing:?}");
    }

    #[test]
    fn the_table_names_real_keys_and_its_units_are_entries_lists_or_leaves() {
        let paths = schema();
        for (key, _) in KEYS {
            assert!(paths.contains(*key), "{key} is not a config key");
            let below: Vec<&String> = paths.iter().filter(|q| q.starts_with(&format!("{key}."))).collect();
            let list = below.iter().all(|q| q.starts_with(&format!("{key}.[]")));
            assert!(
                below.is_empty() || key.ends_with(".*") || list,
                "{key} is a fixed table: classify its keys one by one, not the whole table"
            );
        }
    }

    #[test]
    fn class_for_walks_up_from_an_entry_field() {
        assert_eq!(class_for(&["model"]), Some(INERT));
        assert_eq!(class_for(&["mcp", "cua"]), Some(ALLOWS));
        assert_eq!(class_for(&["mcp", "cua", "allow_read"]), Some(ALLOWS));
        assert_eq!(class_for(&["sandbox", "allow_env"]), Some(ALLOWS));
        assert_eq!(class_for(&["sandbox", "mode"]), Some(ALONE));
        assert_eq!(class_for(&["sandbox", "deny_read"]), Some(DENIES));
        assert_eq!(class_for(&["permissions", "mode"]), Some(ALONE));
        assert_eq!(class_for(&["sandbox"]), None);
        assert_eq!(class_for(&["nope"]), None);
    }

    #[test]
    fn sandbox_and_refusal_loosenings_are_alone_grants_and_wiring_stays_locked() {
        for path in
            [&["sandbox", "mode"][..], &["sandbox", "fallback"], &["sandbox", "network"], &["permissions", "mode"]]
        {
            let class = class_for(path).unwrap_or_else(|| panic!("{path:?} has no class"));
            assert_eq!(
                (class.add, class.remove),
                (Class::Grant { alone: true }, Class::Grant { alone: true }),
                "{path:?}"
            );
        }
        for path in [&["sandbox", "deny_read"][..], &["permissions", "deny"], &["permissions", "ask"]] {
            let class = class_for(path).unwrap_or_else(|| panic!("{path:?} has no class"));
            assert_eq!(class.add, Class::Inert, "{path:?} adding refuses");
            assert_eq!(class.remove, Class::Grant { alone: true }, "{path:?} removing asks alone");
        }
        for path in [
            &["llm"][..],
            &["hub", "budgets", "main"],
            &["hub", "webhooks", "ci"],
            &["hub", "webhooks_listen"],
            &["wake", "webhooks_listen"],
            &["wake", "webhooks", "ci"],
            &["deck", "boundary_url"],
            &["github_gateway"],
        ] {
            assert_eq!(class_for(path), Some(LOCKED), "{path:?} must stay locked");
        }
        // Ordinary grants are still batched into one question.
        assert_eq!(class_for(&["mcp", "cua"]).map(|k| k.add.alone()), Some(false));
        assert_eq!(class_for(&["sandbox", "allow_read"]).map(|k| k.add.alone()), Some(false));
    }

    #[test]
    fn places_resolve_entries_tables_and_unknowns() {
        assert_eq!(place(&["mcp", "cua"]), Place::Unit(ALLOWS));
        assert_eq!(place(&["mcp"]), Place::Table);
        assert_eq!(place(&[]), Place::Table);
        assert_eq!(place(&["sandbox", "mode"]), Place::Unit(ALONE));
        assert_eq!(place(&["sandbox"]), Place::Table);
        assert_eq!(place(&["sandbox", "nope"]), Place::Unknown);
        assert_eq!(place(&["modle"]), Place::Unknown);
        assert_eq!(place(&["providers", "local"]), Place::Unit(INERT));
        assert_eq!(place(&["sandbox", "deny_read"]), Place::Unit(DENIES));
    }
}
