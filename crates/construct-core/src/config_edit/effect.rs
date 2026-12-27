//! What a grant will do, in construct's words: one line per changed unit,
//! resolved paths, and a warning when a higher config layer will hide it.
//!
//! The design choice: every sentence comes from the key, the class table and
//! the field's `///` doc; the model's edit text is never part of it.

use super::diff::Change;
use super::judge::Judged;
use crate::config::Config;
use crate::config::schema::{self, Node};
use crate::permission::OWN_PERMISSIONS;
use crate::sandbox::{Policy, expand_home};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use toml::Value;

/// The schema docs, read once for a panel's grant lines.
pub(super) fn docs() -> BTreeMap<String, Node> {
    schema::nodes::<Config>().0
}

/// Whether an answer of `session` can make this unit live without writing it.
pub(super) fn can_apply_live(change: &Change) -> bool {
    let path: Vec<&str> = change.path.iter().map(String::as_str).collect();
    matches!(path.as_slice(), ["sandbox", "allow_read" | "allow_write"] | ["mcp", _] | ["permissions", "allow"])
}

/// The effect of `grant` in construct's words, one line.
pub(super) fn effect(grant: &Judged, cwd: &Path, docs: &BTreeMap<String, Node>) -> String {
    let change = &grant.change;
    let path: Vec<&str> = change.path.iter().map(String::as_str).collect();
    match path.as_slice() {
        ["sandbox", list @ ("allow_read" | "allow_write")] => {
            let paths = added_strings(change);
            if paths.is_empty() {
                return generic(change, docs);
            }
            let verb = if *list == "allow_write" { "write" } else { "read" };
            format!("tools may {verb} {}", displays(cwd, &paths))
        }
        ["sandbox", "allow_env"] => {
            let names: Vec<String> = added_strings(change).iter().map(|n| format!("${n}")).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            format!("shell commands get {} and can send it anywhere they can connect", list(&names))
        }
        ["sandbox", "mode"] => match change.new.as_ref().and_then(Value::as_str) {
            Some("off") => format!("tools run with {OWN_PERMISSIONS}"),
            Some(mode) => format!("sandbox mode becomes `{mode}`"),
            None => "sandbox mode returns to `workspace`".into(),
        },
        ["sandbox", "fallback"] => match change.new.as_ref().and_then(Value::as_str) {
            Some("off") => {
                format!("shell commands run without a sandbox on a machine that has none, with {OWN_PERMISSIONS}")
            }
            Some("ask") => "shell commands ask before running without a sandbox on a machine that has none".into(),
            Some("refuse") => "shell commands refuse to run on a machine that has none".into(),
            Some(other) => format!("sandbox fallback becomes `{other}`"),
            None => "sandbox fallback returns to `ask`".into(),
        },
        ["sandbox", "network"] => match change.new.as_ref().and_then(Value::as_str) {
            Some("off") => "shell commands run without network access".into(),
            _ => "shell commands may use the network".into(),
        },
        ["sandbox", "deny_read"] => {
            let removed = removed_strings(change);
            if removed.is_empty() {
                generic(change, docs)
            } else {
                format!("no longer denies files matching {}", list(&removed))
            }
        }
        ["permissions", "mode"] => match change.new.as_ref().and_then(Value::as_str) {
            Some("auto") => {
                "allows benign reads outside the workspace without asking; gates risky commands, external writes, and host operations".into()
            }
            Some("strict") => "asks before every non-fast shell command, outside path, and operation".into(),
            _ => "asks before outside paths, host operations, and catastrophic shell commands".into(),
        },
        ["permissions", ask_or_deny @ ("ask" | "deny")] => {
            let removed = removed_strings(change);
            if removed.is_empty() {
                generic(change, docs)
            } else {
                let what = if *ask_or_deny == "ask" { "always-ask" } else { "hard-deny" };
                let plural = if removed.len() == 1 { "" } else { "s" };
                format!("removes the {what} rule{plural} {}", list(&removed))
            }
        }
        ["mcp", name] => {
            let mut line = format!("{} the {name} MCP server", if change.old.is_none() { "starts" } else { "reloads" });
            let paths = mcp_paths(change, cwd);
            if !paths.is_empty() {
                line.push_str("; ");
                line.push_str(&paths.join("; "));
            }
            line
        }
        ["permissions", "allow"] => {
            let rules = added_strings(change);
            if rules.is_empty() { generic(change, docs) } else { rule_effects(cwd, &rules) }
        }
        ["github", "allow"] => {
            let items = added_strings(change);
            format!("allows GitHub permission {}", list(&items))
        }
        ["github", "repos"] => format!("allows GitHub repositories {}", list(&added_strings(change))),
        ["github", "mode"] => format!("sets GitHub mode to {}", short(change.new.as_ref())),
        ["github", "token"] => "changes where GitHub tokens come from".into(),
        ["permissions", "classifier"] => format!("sets the permission classifier to {}", short(change.new.as_ref())),
        ["permissions", "classifier_max_denials"] => {
            format!("sets the classifier denial limit to {}", short(change.new.as_ref()))
        }
        ["jev", "url"] => format!("sends TYPESAFE_API_KEY to {}", short(change.new.as_ref())),
        ["tools", "disabled"] => {
            let old = strings(change.old.as_ref());
            let new = strings(change.new.as_ref());
            let removed: Vec<&str> = old.into_iter().filter(|s| !new.contains(s)).collect();
            if removed.is_empty() { generic(change, docs) } else { format!("re-enables {}", list(&removed)) }
        }
        ["wakes"] => {
            let names = wake_names(change);
            if names.is_empty() {
                "adds a wake trigger that can run the agent unattended".into()
            } else {
                let refs: Vec<&str> = names.iter().map(String::as_str).collect();
                format!("adds wake trigger {}", list(&refs))
            }
        }
        _ => generic(change, docs),
    }
}

/// Lines saying a higher layer (environment, or the project file for a global
/// edit) sets a key inside `change`, so the edit will not take effect while it
/// does. A project list union adds to the global list, so it cannot hide a
/// global edit; a project edit is not hidden by its own layer (#583).
pub(super) fn override_warnings(change: &Change, merged: &Config, layer: super::Layer) -> Vec<String> {
    let path: Vec<&str> = change.path.iter().map(String::as_str).collect();
    let mut out = Vec::new();
    for (key, source) in &merged.provenance {
        if !matches!(*source, "env" | "project") {
            continue;
        }
        if *source == "project" && (layer == super::Layer::Project || crate::config::project_list_union(key)) {
            continue;
        }
        let set: Vec<&str> = key.split('.').collect();
        if !overlaps(&path, &set) {
            continue;
        }
        let warning = match *source {
            "env" => {
                let var = crate::config::env_var_for(key).unwrap_or(key.as_str());
                format!("{var} sets {key}; this change won't take effect while it is set")
            }
            _ => format!("the project file sets {key}; this change won't take effect while it is set"),
        };
        if !out.contains(&warning) {
            out.push(warning);
        }
    }
    out
}

/// A configured path resolved for display: the real path, plus the written
/// spelling when they differ (`~`, symlinks, relative paths).
pub(super) fn resolve(cwd: &Path, raw: &str) -> (PathBuf, String) {
    let raw = raw.trim();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let path = match (raw, home) {
        ("~", Some(home)) => home,
        (_, _) if raw.starts_with("~/") => expand_home(raw),
        (_, _) => PathBuf::from(raw),
    };
    let path = if path.is_absolute() { path } else { cwd.join(path) };
    let real = Policy::real(&path);
    let shown =
        if real == Path::new(raw) { real.display().to_string() } else { format!("{} (written {raw})", real.display()) };
    (real, shown)
}

fn generic(change: &Change, docs: &BTreeMap<String, Node>) -> String {
    let key = change.key();
    match doc_for(&change.path, docs) {
        Some(doc) => format!("{key}: {}", brief(doc)),
        None if change.new.is_none() => format!("removes {key}"),
        None => format!("changes {key}"),
    }
}

fn doc_for(path: &[String], docs: &BTreeMap<String, Node>) -> Option<&'static str> {
    let mut best: Option<(usize, &'static str)> = None;
    for pattern in docs.keys() {
        let pat: Vec<&str> = pattern.split('.').collect();
        if pat.len() > path.len() || !pat.iter().zip(path).all(|(p, k)| *p == "*" || *p == "[]" || *p == k.as_str()) {
            continue;
        }
        if let Some((_, doc)) = schema::resolve(docs, pattern)
            && best.is_none_or(|(len, _)| pat.len() > len)
        {
            best = Some((pat.len(), doc));
        }
    }
    best.map(|(_, doc)| doc)
}

fn brief(doc: &str) -> &str {
    doc.split(". ").next().unwrap_or(doc).trim_end_matches('.')
}

fn overlaps(a: &[&str], b: &[&str]) -> bool {
    a.iter().zip(b).all(|(x, y)| x == y)
}

fn strings(v: Option<&Value>) -> Vec<&str> {
    v.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect()
}

fn added_strings(change: &Change) -> Vec<&str> {
    change.added().into_iter().filter_map(Value::as_str).collect()
}

fn removed_strings(change: &Change) -> Vec<&str> {
    let after = strings(change.new.as_ref());
    strings(change.old.as_ref()).into_iter().filter(|s| !after.contains(s)).collect()
}

fn displays(cwd: &Path, raws: &[&str]) -> String {
    raws.iter().map(|raw| resolve(cwd, raw).1).collect::<Vec<_>>().join(", ")
}

fn list(items: &[&str]) -> String {
    items.iter().map(|s| format!("`{s}`")).collect::<Vec<_>>().join(", ")
}

fn rule_effects(cwd: &Path, rules: &[&str]) -> String {
    rules.iter().map(|rule| permission_rule(cwd, rule)).collect::<Vec<_>>().join("; ")
}

fn permission_rule(cwd: &Path, rule: &str) -> String {
    let Some((kind, pat)) = rule.split_once(':') else {
        return format!("allows permission rule {rule}");
    };
    let pat = pat.trim();
    let path = || {
        if pat.contains(['*', '?', '[', '{']) { pat.to_string() } else { resolve(cwd, pat).1 }
    };
    match kind.trim().to_ascii_lowercase().as_str() {
        "read" => format!("tools may read {}", path()),
        "write" => format!("tools may write {}", path()),
        "path" => format!("tools may read or write {}", path()),
        "shell" | "bash" => format!("shell may run {pat}"),
        "op" | "operation" => format!("operations matching {pat} may run"),
        _ => format!("allows permission rule {rule}"),
    }
}

fn mcp_paths(change: &Change, cwd: &Path) -> Vec<String> {
    let old = change.old.as_ref().and_then(Value::as_table);
    let new = change.new.as_ref().and_then(Value::as_table);
    let mut out = Vec::new();
    for (field, verb) in [("allow_read", "read"), ("allow_write", "write")] {
        let before = strings(old.and_then(|t| t.get(field)));
        let after = strings(new.and_then(|t| t.get(field)));
        let added: Vec<&str> = after.into_iter().filter(|p| !before.contains(p)).collect();
        if !added.is_empty() {
            out.push(format!("tools may {verb} {}", displays(cwd, &added)));
        }
    }
    out
}

fn wake_names(change: &Change) -> Vec<String> {
    let old = change.old.as_ref().and_then(Value::as_array);
    let new = change.new.as_ref().and_then(Value::as_array);
    let mut out = Vec::new();
    for entry in new.into_iter().flatten() {
        if old.is_some_and(|old| old.contains(entry)) {
            continue;
        }
        if let Some(name) = entry.get("name").and_then(Value::as_str) {
            out.push(name.to_string());
        }
    }
    out
}

fn short(v: Option<&Value>) -> String {
    match v {
        None => "nothing".into(),
        Some(v) => crate::text::truncate(&v.to_string(), 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(old: &str, new: &str) -> Change {
        let old: toml::Table = toml::from_str(old).unwrap();
        let new: toml::Table = toml::from_str(new).unwrap();
        super::super::diff::changes(&old, &new).remove(0)
    }

    #[test]
    fn session_is_only_offered_for_live_units() {
        assert!(can_apply_live(&change("", "[sandbox]\nallow_write = [\"/tmp/x\"]\n")));
        assert!(can_apply_live(&change("", "[mcp.calc]\ncommand = \"x\"\n")));
        assert!(can_apply_live(&change("", "[permissions]\nallow = [\"read:/srv/**\"]\n")));
        assert!(!can_apply_live(&change("", "[providers.work]\nbase_url = \"https://x/v1\"\n")));
        assert!(!can_apply_live(&change("", "[github]\nmode = \"off\"\n")));
    }

    #[test]
    fn sandbox_loosenings_state_their_effect() {
        let docs = docs();
        let judged = |old, new| {
            let change = change(old, new);
            let class = change.class();
            Judged { change, class, reason: None, sends: vec![] }
        };
        let off = judged("[sandbox]\nmode = \"workspace\"\n", "[sandbox]\nmode = \"off\"\n");
        assert_eq!(
            effect(&off, Path::new("/tmp"), &docs),
            "tools run with your own permissions: every file you can reach, the network, and construct's own keys"
        );
        let net = judged("", "[sandbox]\nnetwork = \"off\"\n");
        assert_eq!(effect(&net, Path::new("/tmp"), &docs), "shell commands run without network access");
        let env = judged("[sandbox]\nallow_env = [\"A_KEY\"]\n", "[sandbox]\nallow_env = [\"A_KEY\", \"NPM_TOKEN\"]\n");
        assert_eq!(
            effect(&env, Path::new("/tmp"), &docs),
            "shell commands get `$NPM_TOKEN` and can send it anywhere they can connect"
        );
        let deny = judged("[permissions]\ndeny = [\"shell:rm*\"]\n", "");
        assert_eq!(effect(&deny, Path::new("/tmp"), &docs), "removes the hard-deny rule `shell:rm*`");
    }

    #[test]
    fn a_higher_layer_warns_when_it_sets_the_key() {
        let mut merged = Config::default();
        merged.provenance.insert("base_url".into(), "env");
        assert_eq!(
            override_warnings(
                &change("base_url = \"https://a/v1\"\n", "base_url = \"https://b/v1\"\n"),
                &merged,
                super::super::Layer::Global
            ),
            vec!["CONSTRUCT_BASE_URL sets base_url; this change won't take effect while it is set"]
        );
        merged.provenance.clear();
        merged.provenance.insert("sandbox.mode".into(), "project");
        let warned =
            override_warnings(&change("", "[sandbox]\nmode = \"off\"\n"), &merged, super::super::Layer::Global);
        assert!(warned.first().is_some_and(|w| w.contains("project file")), "{warned:?}");
        let project_edit =
            override_warnings(&change("", "[sandbox]\nmode = \"off\"\n"), &merged, super::super::Layer::Project);
        assert!(project_edit.is_empty(), "{project_edit:?}");
        merged.provenance.clear();
        merged.provenance.insert("sandbox.allow_write".into(), "project");
        let union =
            override_warnings(&change("", "[sandbox]\nallow_write = [\"/x\"]\n"), &merged, super::super::Layer::Global);
        assert!(union.is_empty(), "{union:?}");
    }
}
