//! The baked config layer (#271): a config.toml compiled into the binary so a
//! dropped construct runs pre-configured with zero setup. `CONSTRUCT_BAKE_CONFIG`
//! at build time embeds the file (build.rs); this module lays the on-disk config
//! and the project's file over it. A stamped binary (#363, `stamp.rs`) adds its
//! own layer between the two. Precedence is baked < stamped < file < project <
//! env < flags, and every key remembers which layer set it — `construct config`
//! prints that provenance, because invisible config in a dropped tool is a
//! debugging nightmare. Policy bakes (endpoint, model, sandbox, tools); secrets
//! never do — keys resolve through secretspec at runtime, so a copied binary
//! carries no credential.

use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::path::Path;

/// The baked layer; empty in an ordinary build (build.rs writes the file).
const BAKED: &str = include_str!(concat!(env!("OUT_DIR"), "/baked-config.toml"));

/// Which layer set a key: `"baked"`, `"stamped"`, `"file"`, `"project"` or `"env"`.
pub type Sources = BTreeMap<String, &'static str>;

/// The merged TOML layers before deserialization into `Config`.
/// Keeping this module in terms of TOML tables keeps it independent of
/// `Config` and its fields.
#[derive(Clone, Debug)]
pub(super) struct Merged {
    pub(super) table: toml::Table,
    pub(super) window_pinned: bool,
    pub(super) provenance: Sources,
}

/// Read one layer file: missing is the zero-config case.
pub(super) fn read_layer(path: &Path) -> Result<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Read the global file (`project` is none when no cwd is known) and merge it
/// over the stamped and baked ones, then the project file when given.
pub(super) fn load(global: &Path, project: Option<&Path>, stamped: Option<&toml::Table>) -> Result<Merged> {
    let file = read_layer(global)?;
    let project_text = match project {
        Some(path) => read_layer(path)?,
        None => String::new(),
    };
    merge_text(global, project, &file, &project_text, stamped)
}

/// `text` as the global file layer at `global`, with the project file on disk
/// beside it: how an edit to the global file is checked (#555, #583).
pub(super) fn load_global_text(
    global: &Path,
    project: &Path,
    text: &str,
    stamped: Option<&toml::Table>,
) -> Result<Merged> {
    let project_text = read_layer(project)?;
    merge_text(global, Some(project), text, &project_text, stamped)
}

/// `text` as the project file layer at `project`, with the global file on disk
/// underneath it: how an edit to the project file is checked (#555, #583).
pub(super) fn load_project_text(
    global: &Path,
    project: &Path,
    text: &str,
    stamped: Option<&toml::Table>,
) -> Result<Merged> {
    let file = read_layer(global)?;
    merge_text(global, Some(project), &file, text, stamped)
}

/// `text` as the only file layer, for `Config::load_text`'s global-only path.
pub(super) fn load_global_only_text(global: &Path, text: &str, stamped: Option<&toml::Table>) -> Result<Merged> {
    merge_text(global, None, text, "", stamped)
}

fn merge_text(
    global: &Path,
    project: Option<&Path>,
    file: &str,
    project_text: &str,
    stamped: Option<&toml::Table>,
) -> Result<Merged> {
    let stamped = stamped.cloned().unwrap_or_default();
    parse_layers(BAKED, stamped, file, project_text).with_context(|| match project {
        Some(project) => format!("baked and stamped config + {} and {}", global.display(), project.display()),
        None => format!("baked and stamped config + {}", global.display()),
    })
}

/// The two file layers alone, without baked, stamped or env: the file diff an
/// edit is judged against (#555, #583).
pub(super) fn file_table(global: &str, project: &str) -> Result<toml::Table> {
    parse_layers("", toml::Table::new(), global, project).map(|m| m.table)
}

/// Merge the TOML layers: baked < stamped < global file < project file. Split
/// out from `load` so the precedence rules are testable without a build-time
/// bake or a filesystem.
fn parse_layers(baked: &str, stamped: toml::Table, file: &str, project: &str) -> Result<Merged> {
    let mut base: toml::Table = toml::from_str(baked).context("parsing the baked layer")?;
    let over: toml::Table = toml::from_str(file).context("parsing the file layer")?;
    let project: toml::Table = toml::from_str(project).context("parsing the project layer")?;
    let window_pinned = [&base, &stamped, &over, &project].iter().any(|t| t.contains_key("context_window"));
    let mut provenance = leaf_sources(&base, "", "baked");
    provenance.extend(leaf_sources(&stamped, "", "stamped"));
    provenance.extend(leaf_sources(&over, "", "file"));
    merge(&mut base, stamped);
    merge(&mut base, over);
    for (key, source) in leaf_sources(&project, "", "project") {
        if project_unions(&key) && !union_adds(&base, &project, &key) {
            continue;
        }
        provenance.insert(key, source);
    }
    merge_project(&mut base, project, &mut Vec::new());
    Ok(Merged { table: base, window_pinned, provenance })
}

/// Keys whose project-layer list is added to the global list, never replaced:
/// allow and deny lists, so a project cannot erase a global refusal or grant.
pub(super) fn project_unions(path: &str) -> bool {
    const UNIONS: &[&str] = &[
        "sandbox.allow_env",
        "sandbox.allow_read",
        "sandbox.allow_write",
        "sandbox.deny_read",
        "permissions.allow",
        "permissions.ask",
        "permissions.deny",
        "github.allow",
        "github.repos",
        "tools.disabled",
    ];
    UNIONS.contains(&path)
        || path
            .strip_prefix("mcp.")
            .and_then(|rest| rest.split_once('.'))
            .is_some_and(|(_, field)| matches!(field, "allow_read" | "allow_write" | "secrets"))
}

/// Merge the project layer over the already-merged lower layers: tables key
/// by key, union lists appended, everything else replaced whole.
fn merge_project(base: &mut toml::Table, over: toml::Table, path: &mut Vec<String>) {
    for (key, value) in over {
        path.push(key.clone());
        let dotted = path.join(".");
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(base_t)), toml::Value::Table(over_t)) => merge_project(base_t, over_t, path),
            (Some(toml::Value::Array(base_a)), toml::Value::Array(over_a)) if project_unions(&dotted) => {
                for item in over_a {
                    if !base_a.contains(&item) {
                        base_a.push(item);
                    }
                }
            }
            (_, value) => {
                base.insert(key, value);
            }
        }
        path.pop();
    }
}

/// Whether the project array at `path` adds an item the merged lower layers
/// don't already have.
fn union_adds(base: &toml::Table, project: &toml::Table, path: &str) -> bool {
    let base_items = lookup(base, path).and_then(toml::Value::as_array);
    let Some(project_items) = lookup(project, path).and_then(toml::Value::as_array) else {
        return false;
    };
    project_items.iter().any(|item| !base_items.is_some_and(|items| items.contains(item)))
}

fn lookup<'a>(table: &'a toml::Table, path: &str) -> Option<&'a toml::Value> {
    let mut parts = path.split('.').peekable();
    let mut table = table;
    while let Some(seg) = parts.next() {
        let value = table.get(seg)?;
        if parts.peek().is_none() {
            return Some(value);
        }
        table = value.as_table()?;
    }
    None
}

/// One-run env overrides (`CONSTRUCT_*`): environment variable name and the
/// dotted TOML key it sets. Single source of truth for both merging and
/// provenance.
const ENV_OVERRIDES: &[(&str, &str)] = &[
    ("CONSTRUCT_BASE_URL", "base_url"),
    ("CONSTRUCT_MODEL", "model"),
    ("CONSTRUCT_SANDBOX", "sandbox.mode"),
    ("CONSTRUCT_SANDBOX_MEMORY_MAX", "sandbox.memory_max"),
    ("CONSTRUCT_JEV", "jev.mode"),
    ("CONSTRUCT_TOOLS_WEB_SEARCH", "tools.web.search"),
    ("CONSTRUCT_TOOLS_CODEMODE", "tools.codemode.mode"),
];

/// Environment overrides applied after deserialization rather than as raw
/// TOML, so the warning path can still name the variable that set the key.
const EXTRA_ENV: &[(&str, &str)] = &[
    ("CONSTRUCT_CONTEXT_STRATEGY", "context.strategy"),
    ("CONSTRUCT_GITHUB_MODE", "github.mode"),
    ("DECK_BOUNDARY_URL", "deck.boundary_url"),
    ("DECK_GITHUB_URL", "github_gateway"),
];

/// The environment variable that can override `key`, if one can.
pub(super) fn env_var(key: &str) -> Option<&'static str> {
    ENV_OVERRIDES.iter().chain(EXTRA_ENV).find(|&&(_, k)| k == key).map(|&(var, _)| var)
}

/// Apply the `CONSTRUCT_*` env layer over `merged` and record `"env"` provenance.
pub(super) fn apply_env(merged: &mut Merged) {
    apply_env_from(merged, |var| std::env::var(var).ok());
}

fn apply_env_from(merged: &mut Merged, mut lookup: impl FnMut(&str) -> Option<String>) {
    let mut env = toml::Table::new();
    for &(var, key) in ENV_OVERRIDES {
        if let Some(v) = lookup(var) {
            set_dotted(&mut env, key, toml::Value::String(v));
        }
    }
    if env.is_empty() {
        return;
    }
    merged.provenance.extend(leaf_sources(&env, "", "env"));
    merge(&mut merged.table, env);
}

/// Insert `value` at a dotted path (`"tools.web.search"`), creating any
/// intermediate tables along the way.
fn set_dotted(table: &mut toml::Table, dotted: &str, value: toml::Value) {
    match dotted.split_once('.') {
        None => {
            table.insert(dotted.to_string(), value);
        }
        Some((head, rest)) => {
            let entry = table.entry(head.to_string()).or_insert_with(|| toml::Value::Table(toml::Table::new()));
            if !entry.is_table() {
                *entry = toml::Value::Table(toml::Table::new());
            }
            if let toml::Value::Table(child) = entry {
                set_dotted(child, rest, value);
            }
        }
    }
}

/// Tables merge key by key down to the leaves; any other value (scalar,
/// array) is replaced whole by the upper layer — a file's `disabled` list
/// overrides the baked one, it does not extend it.
fn merge(base: &mut toml::Table, over: toml::Table) {
    for (key, value) in over {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(base_t)), toml::Value::Table(over_t)) => merge(base_t, over_t),
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

/// Every leaf key of a layer, dotted (`sandbox.mode`), tagged with its source.
fn leaf_sources(table: &toml::Table, prefix: &str, source: &'static str) -> Sources {
    let mut out = Sources::new();
    for (key, value) in table {
        let path = if prefix.is_empty() { key.clone() } else { format!("{prefix}.{key}") };
        match value {
            toml::Value::Table(t) => out.extend(leaf_sources(t, &path, source)),
            _ => {
                out.insert(path, source);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn into_config(m: Merged) -> Result<Config> {
        let mut cfg: Config = toml::Value::Table(m.table).try_into().context("in the merged config")?;
        cfg.window_pinned = m.window_pinned;
        cfg.provenance = m.provenance;
        Ok(cfg)
    }

    fn parse_two(baked: &str, file: &str) -> Result<Config> {
        into_config(parse_layers(baked, toml::Table::new(), file, "")?)
    }

    fn parse_four(baked: &str, stamped: &str, file: &str, project: &str) -> Result<Config> {
        into_config(parse_layers(baked, toml::from_str(stamped).unwrap(), file, project)?)
    }

    #[test]
    fn the_stamped_layer_sits_between_baked_and_file() {
        let stamped: toml::Table =
            toml::from_str("model = \"stamped-model\"\nllm = \"hub\"\n[sandbox]\nmode = \"read-only\"\n").unwrap();
        let cfg = into_config(
            parse_layers(
                "model = \"baked\"\nbase_url = \"https://baked.invalid/v1\"\n",
                stamped,
                "[sandbox]\nmode = \"off\"\n",
                "",
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(cfg.model, "stamped-model");
        assert_eq!(cfg.llm, crate::config::Llm::Hub);
        assert_eq!(cfg.sandbox.mode, "off");
        assert_eq!(cfg.provenance["model"], "stamped");
        assert_eq!(cfg.provenance["llm"], "stamped");
        assert_eq!(cfg.provenance["base_url"], "baked");
        assert_eq!(cfg.provenance["sandbox.mode"], "file");
    }

    #[test]
    fn env_layer_merges_dotted_keys_without_clobbering_siblings() {
        let mut merged = parse_layers(
            "",
            toml::Table::new(),
            "[sandbox]\nallow_read = [\"/tmp\"]\n[tools]\ndisabled = [\"web\"]\n",
            "",
        )
        .unwrap();
        apply_env_from(&mut merged, |k| match k {
            "CONSTRUCT_SANDBOX" => Some("read-only".into()),
            "CONSTRUCT_TOOLS_WEB_SEARCH" => Some("ddg".into()),
            _ => None,
        });
        let cfg = into_config(merged).unwrap();
        assert_eq!(cfg.sandbox.mode, "read-only");
        assert_eq!(cfg.sandbox.allow_read, vec!["/tmp".to_string()]);
        assert_eq!(cfg.tools.disabled, vec!["web".to_string()]);
        assert_eq!(cfg.tools.web.search, "ddg");
        assert_eq!(cfg.provenance["sandbox.mode"], "env");
        assert_eq!(cfg.provenance["sandbox.allow_read"], "file");
        assert_eq!(cfg.provenance["tools.web.search"], "env");
    }

    #[test]
    fn file_overrides_baked_key_by_key_and_tables_merge() {
        let cfg = parse_two(
            "model = \"baked-model\"\nbase_url = \"https://baked.invalid/v1\"\n[sandbox]\nmode = \"workspace\"\n",
            "model = \"file-model\"\n[sandbox]\nallow_read = [\"/tmp\"]\n",
        )
        .unwrap();
        assert_eq!(cfg.model, "file-model");
        assert_eq!(cfg.base_url, "https://baked.invalid/v1");
        assert_eq!(cfg.sandbox.mode, "workspace");
        assert_eq!(cfg.provenance["model"], "file");
        assert_eq!(cfg.provenance["base_url"], "baked");
        assert_eq!(cfg.provenance["sandbox.mode"], "baked");
        assert_eq!(cfg.provenance["sandbox.allow_read"], "file");
    }

    #[test]
    fn an_empty_bake_is_an_ordinary_build() {
        let cfg = parse_two("", "model = \"m\"\n").unwrap();
        assert_eq!(cfg.model, "m");
        assert_eq!(cfg.provenance["model"], "file");
        let empty = parse_two("", "").unwrap();
        assert_eq!(empty.model, Config::default().model);
        assert!(empty.provenance.is_empty());
    }

    #[test]
    fn a_baked_window_pins_like_a_file_one() {
        assert!(parse_two("context_window = 8000\n", "").unwrap().window_pinned);
        assert!(parse_two("", "context_window = 8000\n").unwrap().window_pinned);
        assert!(!parse_two("model = \"m\"\n", "").unwrap().window_pinned);
    }

    #[test]
    fn arrays_replace_whole_not_append() {
        let cfg = parse_two("[tools]\ndisabled = [\"web\", \"mcp\"]\n", "[tools]\ndisabled = [\"web\"]\n").unwrap();
        assert_eq!(cfg.tools.disabled, vec!["web".to_string()]);
    }

    #[test]
    fn the_project_layer_overrides_scalars_and_env_wins_over_it() {
        let mut merged = parse_layers(
            "model = \"baked\"\n",
            toml::Table::new(),
            "model = \"global\"\nbase_url = \"https://global.invalid/v1\"\n[sandbox]\nmode = \"workspace\"\n",
            "model = \"project\"\n[sandbox]\nmode = \"read-only\"\n",
        )
        .unwrap();
        let cfg = into_config(merged.clone()).unwrap();
        assert_eq!(cfg.model, "project");
        assert_eq!(cfg.base_url, "https://global.invalid/v1");
        assert_eq!(cfg.sandbox.mode, "read-only");
        assert_eq!(cfg.provenance["model"], "project");
        assert_eq!(cfg.provenance["base_url"], "file");
        assert_eq!(cfg.provenance["sandbox.mode"], "project");
        apply_env_from(&mut merged, |k| (k == "CONSTRUCT_MODEL").then(|| "env".into()));
        let cfg = into_config(merged).unwrap();
        assert_eq!(cfg.model, "env");
        assert_eq!(cfg.provenance["model"], "env");
    }

    #[test]
    fn project_allow_and_deny_lists_add_to_the_global_lists() {
        let cfg = parse_four(
            "",
            "",
            "model = \"m\"\n[sandbox]\nallow_read = [\"/global\"]\ndeny_read = [\"**/.env\"]\n[permissions]\ndeny = [\"shell:rm*\"]\nallow = [\"read:/global/**\"]\n[tools]\ndisabled = [\"web\"]\n",
            "[sandbox]\nallow_read = [\"/project\"]\ndeny_read = []\n[permissions]\ndeny = [\"shell:dd*\"]\nallow = []\n[tools]\ndisabled = [\"memory\"]\n",
        )
        .unwrap();
        assert_eq!(cfg.sandbox.allow_read, vec!["/global", "/project"]);
        assert_eq!(cfg.sandbox.deny_read, vec!["**/.env"]);
        assert_eq!(cfg.permissions.deny, vec!["shell:rm*", "shell:dd*"]);
        assert_eq!(cfg.permissions.allow, vec!["read:/global/**"]);
        assert_eq!(cfg.tools.disabled, vec!["web", "memory"]);
        assert_eq!(cfg.provenance["sandbox.allow_read"], "project");
        assert_eq!(cfg.provenance["sandbox.deny_read"], "file");
        assert_eq!(cfg.provenance["permissions.allow"], "file");
    }

    #[test]
    fn project_cannot_erase_a_global_deny() {
        let cfg = parse_four(
            "",
            "",
            "[permissions]\ndeny = [\"shell:rm*\", \"shell:dd*\"]\n[sandbox]\ndeny_read = [\"**/.env\"]\n",
            "[permissions]\ndeny = [\"shell:rm*\"]\n[sandbox]\ndeny_read = []\n",
        )
        .unwrap();
        assert_eq!(cfg.permissions.deny, vec!["shell:rm*", "shell:dd*"]);
        assert_eq!(cfg.sandbox.deny_read, vec!["**/.env"]);
        assert_eq!(cfg.provenance["permissions.deny"], "file");
        assert_eq!(cfg.provenance["sandbox.deny_read"], "file");
    }

    #[test]
    fn a_project_list_outside_the_unions_replaces_the_global_one() {
        let cfg = parse_four("", "", "[tools]\ninitial = [\"web\"]\n", "[tools]\ninitial = [\"memory\"]\n").unwrap();
        assert_eq!(cfg.tools.initial, vec!["memory"]);
        assert_eq!(cfg.provenance["tools.initial"], "project");
    }

    #[test]
    fn a_bad_layer_names_itself() {
        let err = parse_two("model = ", "").unwrap_err();
        assert!(format!("{err:#}").contains("baked layer"), "{err:#}");
        let err = parse_two("", "model = ").unwrap_err();
        assert!(format!("{err:#}").contains("file layer"), "{err:#}");
        let err = parse_layers("", toml::Table::new(), "", "model = ").unwrap_err();
        assert!(format!("{err:#}").contains("project layer"), "{err:#}");
    }
}
