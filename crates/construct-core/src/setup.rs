//! First-run setup (#516): finding local inference servers, adding providers
//! to `config.toml`, and deciding whether a run has no way to reach a model.
//!
//! The design choice: probing never fails a run — a server that is down, of
//! another kind, or that wants a key simply says nothing — and adding a
//! provider writes its table in place and restores the file when the result
//! would not load, the same guarantee `construct providers add` gives. The
//! key itself is never written here, only the name of the secret holding it.

use crate::config::{Config, Paths, write_atomic};
use crate::endpoint::{self, Endpoint};
use crate::llm::catalog::ModelInfo;
use crate::llm::{self, Client, catalog};
use crate::providers::{Discover, Provider};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::json;
use std::collections::BTreeMap;
use std::time::Duration;

/// A local inference server construct looks for: the port most installs of
/// each default to, and the OpenAI-compatible `/v1` base under it.
pub struct Candidate {
    pub name: &'static str,
    pub url: &'static str,
}

/// The servers background probing knows (#516): Ollama, llama.cpp's server,
/// LM Studio and vLLM, at their default ports.
pub const LOCAL_SERVERS: &[Candidate] = &[
    Candidate { name: "ollama", url: "http://127.0.0.1:11434/v1" },
    Candidate { name: "llama-cpp", url: "http://127.0.0.1:8080/v1" },
    Candidate { name: "lm-studio", url: "http://127.0.0.1:1234/v1" },
    Candidate { name: "vllm", url: "http://127.0.0.1:8000/v1" },
];

/// How long one probe may take before the server counts as absent.
const PROBE_TIMEOUT: Duration = Duration::from_secs(4);

/// What a probe found: the kind of server that answered, and its models.
pub struct Found {
    pub how: Discover,
    pub models: Vec<ModelInfo>,
}

/// Probe one url without auth: the kind of server that answers and what it
/// lists. `None` for anything that does not answer with a model list — a down
/// port, a server that is not one, a server that wants a key.
pub async fn probe(url: &str) -> Option<Found> {
    let ep = Endpoint::named("setup-probe", url, "", BTreeMap::new(), Default::default());
    let client = Client::new(&ep, None).ok()?;
    let (how, models) = tokio::time::timeout(PROBE_TIMEOUT, async {
        let how = llm::discover::guess(&client).await;
        let models = llm::discover::fetch(&client, how).await.ok()?;
        Some((how, models))
    })
    .await
    .ok()
    .flatten()?;
    Some(Found { how, models })
}

/// Probe every known local server at once. The result is in `LOCAL_SERVERS`
/// order, not the order they reply, so the list a picker shows is stable.
pub async fn probe_local() -> Vec<(&'static Candidate, Found)> {
    futures::future::join_all(LOCAL_SERVERS.iter().map(|c| async move { probe(c.url).await.map(|found| (c, found)) }))
        .await
        .into_iter()
        .flatten()
        .collect()
}

/// Whether a run has no way to reach a model and should offer setup: the
/// session's endpoint is off this machine and its declared key does not
/// resolve. A keyless local endpoint (loopback or LAN) works as it is, a hub
/// peer's gateway carries its own credential, and any endpoint whose key is
/// set — none of these need setup (#516).
pub fn needs_setup(cfg: &Config) -> bool {
    let ep = cfg.endpoint();
    ep.key_secret().is_some() && ep.key().is_none() && !endpoint::local(&ep.base_url)
}

/// What adding a provider produced, for the caller to render.
pub struct Added {
    pub name: String,
    pub base_url: String,
    pub discover: Discover,
    pub models: Vec<ModelInfo>,
    pub key_secret: Option<String>,
    /// Whether the declared key resolves right now.
    pub key_set: bool,
    pub file: std::path::PathBuf,
}

/// Add `[providers.<name>]` to `config.toml` in place: refuse a taken name, a
/// bad table and a server that does not answer (unless `discover` is off), and
/// leave the file as it was when the result would not load. `key_secret` names
/// the secret holding the key; the key itself is never written (#516).
pub async fn add_provider(
    cfg: &Config,
    paths: &Paths,
    name: &str,
    url: &str,
    key_secret: Option<String>,
    discover: Option<String>,
) -> Result<Added> {
    let file = paths.config();
    ensure!(
        !cfg.provider_names().iter().any(|n| n == name),
        "{name} is already a provider; edit it in {}",
        file.display()
    );
    let base_url = url.trim_end_matches('/').to_string();
    let decl = Provider { base_url: base_url.clone(), api_key_secret: key_secret.clone(), ..Provider::default() };
    decl.check(name)?;
    let ep = decl.endpoint(name);
    let key = ep.key();
    let client = Client::new(&ep, key.clone())?;
    let how = match discover {
        Some(d) => serde_json::from_value(json!(d))
            .map_err(|_| anyhow!("discover {d:?}: one of openai, vllm, llama.cpp, ollama, off"))?,
        None => llm::discover::guess(&client).await,
    };
    let listed = match how {
        Discover::Off => vec![],
        _ => llm::discover::fetch(&client, how).await.map_err(|e| match (&key, ep.key_secret()) {
            (None, Some(secret)) => {
                anyhow!("{name}: {e:#}; it may want its key: construct secrets set {secret}, then add it again")
            }
            _ => anyhow!(
                "{name}: {e:#}; check --url (up to and including /v1), or pass --discover off to add it unprobed"
            ),
        })?,
    };
    let base_url = ep.base_url.clone();
    let secret_name = ep.key_secret().map(str::to_string);
    let before = std::fs::read_to_string(&file).unwrap_or_default();
    write_atomic(&file, with_table(&before, name, &base_url, key_secret.as_deref(), how)?.as_bytes())?;
    if let Err(e) = Config::load(paths) {
        write_atomic(&file, before.as_bytes())?;
        return Err(e.context(format!("{} would not load with [providers.{name}]; left as it was", file.display())));
    }
    if !listed.is_empty() {
        catalog::store(paths, &base_url, &listed);
    }
    Ok(Added {
        name: name.to_string(),
        base_url,
        discover: how,
        models: listed,
        key_secret: secret_name,
        key_set: key.is_some(),
        file,
    })
}

/// A provider name for a url the user typed: the host's first label, or
/// `local` for a bare address, made config-safe and made unique among those
/// already taken.
pub fn name_for(url: &str, taken: &[String]) -> String {
    let host = endpoint::host_of(url);
    let host = host.trim_matches(|c| c == '[' || c == ']');
    let base = if host.parse::<std::net::IpAddr>().is_ok() {
        "local".to_string()
    } else {
        host.split('.').next().unwrap_or("local").to_string()
    };
    let base: String =
        base.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    let base = base.trim_matches('-');
    let base = if base.is_empty() { "local" } else { base };
    let mut name = base.to_string();
    let mut n = 2;
    while taken.iter().any(|t| t == &name) || name == endpoint::DEFAULT {
        name = format!("{base}-{n}");
        n += 1;
    }
    name
}

/// `text` with `[providers.<name>]` added, everything else as it was.
fn with_table(
    text: &str,
    name: &str,
    base_url: &str,
    api_key_secret: Option<&str>,
    discover: Discover,
) -> Result<String> {
    use toml_edit::{DocumentMut, Item, Table, value};
    let mut doc: DocumentMut = text.parse().context("parsing config.toml")?;
    let providers = doc.entry("providers").or_insert_with(|| {
        let mut t = Table::new();
        t.set_implicit(true);
        Item::Table(t)
    });
    let Some(providers) = providers.as_table_mut() else { bail!("config.toml: `providers` is not a table") };
    let mut t = Table::new();
    t["base_url"] = value(base_url);
    if let Some(s) = api_key_secret {
        t["api_key_secret"] = value(s);
    }
    if discover != Discover::Openai {
        t["discover"] = value(discover.as_str());
    }
    providers.insert(name, Item::Table(t));
    Ok(doc.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_for_reads_the_host_and_stays_unique() {
        assert_eq!(name_for("https://gpubox.example.com/v1", &[]), "gpubox");
        assert_eq!(name_for("http://192.168.1.5:8000/v1", &[]), "local");
        assert_eq!(name_for("http://[fd00::1]:8080/v1", &[]), "local");
        assert_eq!(name_for("https://a_b-c.example.com/v1", &[]), "a_b-c");
        assert_eq!(name_for("https://ex--ample.com/v1", &[]), "ex--ample");
        // A name already taken, or the reserved `default`, gets a number.
        assert_eq!(name_for("https://ai.example.com/v1", &["ai".to_string()]), "ai-2");
        assert_eq!(name_for("https://ai.example.com/v1", &["ai".to_string(), "ai-2".to_string()]), "ai-3");
    }

    #[test]
    fn name_for_avoids_the_default_name() {
        assert_eq!(name_for("https://default.example.com/v1", &[]), "default-2");
    }

    #[test]
    fn with_table_adds_the_provider_and_keeps_the_rest() {
        let before = "model = \"m\"\n";
        let after = with_table(before, "ollama", "http://127.0.0.1:11434/v1", None, Discover::Ollama).unwrap();
        assert!(after.contains("model = \"m\""), "{after}");
        assert!(after.contains("[providers.ollama]"), "{after}");
        assert!(after.contains("base_url = \"http://127.0.0.1:11434/v1\""), "{after}");
        assert!(after.contains("discover = \"ollama\""), "{after}");
        // An openai provider needs no discover line, and a key name is written.
        let keyed = with_table(before, "x", "http://a/v1", Some("X_API_KEY"), Discover::Openai).unwrap();
        assert!(keyed.contains("api_key_secret = \"X_API_KEY\""), "{keyed}");
        assert!(!keyed.contains("discover"), "{keyed}");
    }
}
