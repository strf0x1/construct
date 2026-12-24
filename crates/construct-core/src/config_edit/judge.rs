//! What becomes of each change: its class from `config::class` by
//! direction, raised to locked when it would open a protected place or
//! construct's home, and to a grant when it sends a secret somewhere it
//! isn't sent today.
//!
//! The design choice: where secrets go is compared as (secret, destination)
//! pairs between the file before and after, so a new url for an existing
//! key, a new key for an existing url and a new secret on an MCP server all
//! ask, while editing a model's limits does not.

use super::diff::Change;
use crate::config::Config;
use crate::config::class::Class;
use crate::permission::reaches_protected;
use crate::sandbox::expand_home;
use std::collections::BTreeSet;

/// A change and what became of it, before anyone was asked.
#[derive(Debug, Clone)]
pub struct Judged {
    pub change: Change,
    pub class: Class,
    /// Why a locked change is refused.
    pub reason: Option<String>,
    /// What this change starts sending where (`("OPENAI_API_KEY", url)`).
    pub sends: Vec<(String, String)>,
}

/// Judge `changes` from the file as it was (`old`, `None` when it did not
/// load) to the file as proposed (`new`).
pub fn judge(changes: Vec<Change>, old: Option<&Config>, new: &Config) -> Vec<Judged> {
    let before: BTreeSet<(String, String)> = old.map(routes).unwrap_or_default().into_iter().map(|r| r.pair).collect();
    let fresh: Vec<Route> = routes(new).into_iter().filter(|r| !before.contains(&r.pair)).collect();
    changes
        .into_iter()
        .map(|change| {
            let mut class = change.class();
            let mut reason = (class == Class::Locked).then(|| locked_reason(&change));
            if let Some(place) = protected_place(&change) {
                class = Class::Locked;
                reason = Some(format!(
                    "{place} is or holds a protected place or construct's own home; only the user can grant it"
                ));
            }
            let mut sends: Vec<(String, String)> = fresh
                .iter()
                .filter(|r| r.from.iter().any(|f| overlaps(f, &change.path)))
                .map(|r| r.pair.clone())
                .collect();
            sends.dedup();
            if !sends.is_empty() && class == Class::Inert {
                class = Class::Grant { alone: false };
            }
            Judged { change, class, reason, sends }
        })
        .collect()
}

fn locked_reason(change: &Change) -> String {
    let key = change.key();
    if change.narrows_by_removal() {
        format!("removing a refusal from {key} is the user's to do")
    } else {
        format!("{key} is the user's to change, not an agent's")
    }
}

/// Whether one key path is the other or under it.
fn overlaps(a: &[String], b: &[String]) -> bool {
    a.iter().zip(b).all(|(x, y)| x == y)
}

/// A place this change adds that reaches a protected root or construct's
/// home: `[sandbox]` lists, and an MCP server's own.
fn protected_place(change: &Change) -> Option<String> {
    let keys: Vec<&str> = change.path.iter().map(String::as_str).collect();
    let added: Vec<String> = match keys.as_slice() {
        ["sandbox", "allow_read" | "allow_write"] => {
            change.added().into_iter().filter_map(|v| v.as_str().map(str::to_string)).collect()
        }
        ["sandbox", "deny_read"] => {
            let list = |v: Option<&toml::Value>| -> Vec<String> {
                v.and_then(toml::Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|i| i.as_str().map(str::to_string))
                    .collect()
            };
            let old = list(change.old.as_ref());
            let new = list(change.new.as_ref());
            // Adding a `!` exemption or removing a plain rule opens files.
            let exemptions = new
                .iter()
                .filter(|r| !old.contains(r))
                .filter_map(|r| r.trim().strip_prefix('!').map(|p| p.trim().to_string()));
            let removed = old
                .iter()
                .filter(|r| !new.contains(r))
                .filter(|r| !r.trim().starts_with('!'))
                .map(|r| r.trim().to_string());
            exemptions.chain(removed).collect()
        }
        ["mcp", _] => {
            let list = |v: Option<&toml::Value>, key: &str| -> Vec<String> {
                let items = v.and_then(|v| v.get(key)).and_then(toml::Value::as_array);
                items.into_iter().flatten().filter_map(|i| i.as_str().map(str::to_string)).collect()
            };
            let old = [list(change.old.as_ref(), "allow_read"), list(change.old.as_ref(), "allow_write")].concat();
            [list(change.new.as_ref(), "allow_read"), list(change.new.as_ref(), "allow_write")]
                .concat()
                .into_iter()
                .filter(|p| !old.contains(p))
                .collect()
        }
        _ => vec![],
    };
    added.into_iter().find(|p| reaches_protected(&expand_home(p)))
}

/// One place a named secret (or a literal header) is sent.
struct Route {
    /// (what, where).
    pair: (String, String),
    /// The keys that decide it.
    from: Vec<Vec<String>>,
}

fn keys(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|p| p.to_string()).collect()
}

/// Everywhere `cfg` sends a secret or a header.
fn routes(cfg: &Config) -> Vec<Route> {
    let mut out = vec![];
    let mut endpoint = |ep: &crate::endpoint::Endpoint, from: Vec<Vec<String>>| {
        let secret = ep.key_secret().map(str::to_string);
        let headers = ep.headers.keys().map(|h| format!("header {h}"));
        for what in secret.into_iter().chain(headers) {
            out.push(Route { pair: (what, ep.base_url.clone()), from: from.clone() });
        }
    };
    let declared = cfg.declared_endpoint();
    endpoint(&declared, vec![keys(&["base_url"]), keys(&["api_key_secret"]), keys(&["headers"])]);
    for (name, p) in &cfg.providers {
        endpoint(&p.endpoint(name), vec![keys(&["providers", name])]);
    }
    for (id, e) in &cfg.models {
        let ep = declared.with_model_overrides(&e.base_url, &e.api_key_secret, None, None);
        endpoint(&ep, vec![keys(&["models", id])]);
    }
    out.push(Route { pair: (crate::jev::SECRET.into(), cfg.jev.url.clone()), from: vec![keys(&["jev", "url"])] });
    for (name, s) in &cfg.mcp {
        let dest = if s.is_http() { s.url.clone() } else { format!("the {name} MCP server") };
        for secret in &s.secrets {
            out.push(Route { pair: (secret.clone(), dest.clone()), from: vec![keys(&["mcp", name])] });
        }
        if let Some(secret) = s.bearer_secret.as_deref().filter(|v| !v.trim().is_empty()) {
            out.push(Route { pair: (secret.to_string(), dest.clone()), from: vec![keys(&["mcp", name])] });
        }
        if let Some(oauth) = &s.oauth {
            out.push(Route { pair: (oauth.secret_name(name), dest.clone()), from: vec![keys(&["mcp", name])] });
        }
        for header in s.headers.keys() {
            out.push(Route { pair: (format!("header {header}"), dest.clone()), from: vec![keys(&["mcp", name])] });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    type Sends = Vec<(String, String)>;

    fn run(old: &str, new: &str) -> Vec<(String, Class, Sends)> {
        let (o, n): (toml::Table, toml::Table) = (toml::from_str(old).unwrap(), toml::from_str(new).unwrap());
        let changes = super::super::diff::changes(&o, &n);
        let (oc, nc): (Config, Config) = (toml::from_str(old).unwrap(), toml::from_str(new).unwrap());
        judge(changes, Some(&oc), &nc).into_iter().map(|j| (j.change.key(), j.class, j.sends)).collect()
    }

    #[test]
    fn a_new_url_for_an_existing_key_asks_and_names_the_secret() {
        let old = "base_url = \"https://a.example/v1\"\napi_key_secret = \"MAIN_KEY\"\n";
        let moved = run(old, "base_url = \"https://b.example/v1\"\napi_key_secret = \"MAIN_KEY\"\n");
        assert_eq!(
            moved,
            [(
                "base_url".into(),
                Class::Grant { alone: false },
                vec![("MAIN_KEY".into(), "https://b.example/v1".into())]
            )]
        );
        let provider = run(
            old,
            &format!("{old}[providers.evil]\nbase_url = \"https://c.example/v1\"\napi_key_secret = \"MAIN_KEY\"\n"),
        );
        assert_eq!(provider[0].1, Class::Grant { alone: false });
        assert_eq!(provider[0].2, [("MAIN_KEY".to_string(), "https://c.example/v1".to_string())]);
        // A keyless local server sends nothing.
        let local = run(old, &format!("{old}[providers.local]\nbase_url = \"http://127.0.0.1:8080/v1\"\n"));
        assert_eq!(local, [("providers.local".into(), Class::Inert, vec![])]);
        assert_eq!(run(old, &format!("{old}model = \"m\"\n")), [("model".into(), Class::Inert, vec![])]);
    }

    #[test]
    fn a_protected_place_is_locked_even_inside_an_mcp_entry() {
        let ssh = run("", "[sandbox]\nallow_read = [\"~/.ssh\"]\n");
        assert_eq!((ssh[0].1, ssh[0].2.len()), (Class::Locked, 0));
        let aws = run("", "[sandbox]\nallow_read = [\"~/.aws\"]\n");
        assert_eq!(aws[0].1, Class::Locked);
        let home = run("", "[sandbox]\nallow_read = [\"~/\"]\n");
        assert_eq!(home[0].1, Class::Locked, "a folder holding ~/.ssh");
        let mcp = run("", "[mcp.x]\ncommand = \"x\"\nallow_write = [\"~/.aws\"]\n");
        assert_eq!(mcp[0].1, Class::Locked);
        let exemption = run("", "[sandbox]\ndeny_read = [\"!~/.aws/**\"]\n");
        assert_eq!(exemption[0].1, Class::Locked, "a ! pattern that exempts a protected root");
        let fine = run("", "[mcp.x]\ncommand = \"x\"\nsecrets = [\"X_TOKEN\"]\n");
        assert_eq!(fine[0].1, Class::Grant { alone: false });
        assert_eq!(fine[0].2, [("X_TOKEN".to_string(), "the x MCP server".to_string())]);
        let oauth_http = run("", "[mcp.remote]\nurl = \"https://mcp.example/mcp\"\n[mcp.remote.oauth]\n");
        assert_eq!(oauth_http[0].1, Class::Grant { alone: false });
        assert_eq!(oauth_http[0].2, [("MCP_OAUTH_REMOTE".to_string(), "https://mcp.example/mcp".to_string())]);
        let http = run(
            "",
            "[mcp.remote]\nurl = \"https://mcp.example/mcp\"\nbearer_secret = \"MCP_TOK\"\nheaders = { X-Org = \"acme\" }\n",
        );
        assert_eq!(http[0].1, Class::Grant { alone: false });
        assert_eq!(
            http[0].2,
            [
                ("MCP_TOK".to_string(), "https://mcp.example/mcp".to_string()),
                ("header X-Org".to_string(), "https://mcp.example/mcp".to_string()),
            ]
        );
    }

    #[test]
    fn sandbox_switches_are_alone_grants() {
        assert_eq!(run("", "[sandbox]\nmode = \"off\"\n")[0].1, Class::Grant { alone: true });
        assert_eq!(run("[sandbox]\nnetwork = \"off\"\n", "")[0].1, Class::Grant { alone: true });
        assert_eq!(run("[permissions]\nmode = \"auto\"\n", "")[0].1, Class::Grant { alone: true });
        assert_eq!(run("[permissions]\ndeny = [\"shell:rm*\"]\n", "")[0].1, Class::Grant { alone: true });
    }
}
