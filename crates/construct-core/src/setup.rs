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

/// Whether a run has no way to reach a model and should offer setup: no
/// endpoint in the config can serve a request. An endpoint serves when it is
/// keyless, its declared key resolves, or it is the local `default` (#516);
/// a hub peer's gateway carries its own credential. A named provider counts
/// even when no model of it is selected — `/model` is one step away — so a
/// machine that has added a provider is set up, whatever the current model
/// says (#563).
pub fn needs_setup(cfg: &Config) -> bool {
    if cfg.endpoint().reachable() {
        return false;
    }
    !cfg.providers.iter().any(|(name, p)| p.endpoint(name).reachable())
}

/// The selector of the first model whose endpoint can serve, in catalog
/// order — the top-level catalog and its list, then each provider's,
/// alphabetically. Where a new session with no model asked for lands when its
/// configured model's endpoint cannot (#563); `None` when no listed model's
/// endpoint can serve, which is [`needs_setup`]'s territory.
pub fn fallback_model(cfg: &Config) -> Option<String> {
    cfg.catalog_ids().into_iter().find(|id| cfg.endpoint_for(id).reachable())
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
    let asked: Option<Discover> = match discover {
        Some(d) => Some(
            serde_json::from_value(json!(d))
                .map_err(|_| anyhow!("discover {d:?}: one of openai, vllm, llama.cpp, ollama, off"))?,
        ),
        None => None,
    };
    let mut urls = url_candidates(url);
    // The first url whose server lists its models is the one written.
    // Unprobed, the url is taken as typed (with a scheme).
    if asked == Some(Discover::Off) {
        urls = urls.split_off(urls.len() - 1);
    }
    let mut first_err = None;
    let mut found = None;
    for base_url in &urls {
        let decl = Provider { base_url: base_url.clone(), api_key_secret: key_secret.clone(), ..Provider::default() };
        decl.check(name)?;
        let ep = decl.endpoint(name);
        let key = ep.key();
        let client = Client::new(&ep, key.clone())?;
        let how = match asked {
            Some(how) => how,
            None => llm::discover::guess(&client).await,
        };
        let listed = match how {
            Discover::Off => Ok(vec![]),
            _ => llm::discover::fetch(&client, how).await,
        };
        match listed {
            Ok(listed) => {
                found = Some((ep, key, how, listed));
                break;
            }
            Err(e) => {
                first_err.get_or_insert((ep, key, e));
            }
        }
    }
    let Some((ep, key, how, listed)) = found else {
        let Some((ep, key, e)) = first_err else { bail!("{name}: no url to add") };
        return Err(match (&key, ep.key_secret()) {
            (None, Some(secret)) => {
                anyhow!("{name}: {e:#}; it may want its key: construct secrets set {secret}, then add it again")
            }
            _ => anyhow!(
                "{name}: {e:#}; check --url (up to and including /v1), or pass --discover off to add it unprobed"
            ),
        });
    };
    let keyless = proven_keyless(name, key_secret.is_some(), key.is_some(), how, &ep);
    let key_secret = if keyless { Some(String::new()) } else { key_secret };
    let base_url = ep.base_url.clone();
    let secret_name = if keyless { None } else { ep.key_secret().map(str::to_string) };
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

/// Whether a provider just probed is keyless, and should be written with
/// `api_key_secret = ""` (ADR 0103): its server listed models with no key
/// sent, the user named no key, and without one the name-derived secret it
/// would wait on never resolves, so setup would open on every run. A preset
/// and OpenRouter keep their key: OpenRouter's list is public, its chat is
/// not. An unprobed add proves nothing.
fn proven_keyless(name: &str, key_named: bool, key_sent: bool, how: Discover, ep: &Endpoint) -> bool {
    !key_named
        && !key_sent
        && how != Discover::Off
        && ep.key_secret().is_some()
        && !crate::providers::is_preset(name)
        && !endpoint::is_openrouter(&ep.base_url)
}

/// The urls to try for what the user typed or pasted, best first: trimmed,
/// `http://` added when no scheme is given (a bare `host:port` is a local
/// server more often than not), and `/v1` tried before the url as typed when
/// it does not already end there. `/v1` goes first because Ollama and
/// llama.cpp answer their own discovery at the root, but serve chat only
/// under `/v1`; the url as typed stays for a server whose OpenAI path is
/// elsewhere. Unprobed (`discover off`), only the url as typed is used.
fn url_candidates(typed: &str) -> Vec<String> {
    let t = typed.trim().trim_end_matches('/');
    let url = if t.contains("://") { t.to_string() } else { format!("http://{t}") };
    if url.ends_with("/v1") { vec![url] } else { vec![format!("{url}/v1"), url] }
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
    use crate::models::ModelEntry;
    use crate::providers::Reach;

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
    fn only_a_probe_that_answered_keyless_on_a_keyed_name_records_keyless() {
        let ep = |name: &str, url: &str| Provider { base_url: url.into(), ..Provider::default() }.endpoint(name);
        let host = ep("gpubox", "http://gpubox:8000/v1");
        assert_eq!(host.key_secret(), Some("GPUBOX_API_KEY"));
        assert!(proven_keyless("gpubox", false, false, Discover::Openai, &host), "listed with no key: keyless");
        assert!(!proven_keyless("gpubox", true, false, Discover::Openai, &host), "the user named a key");
        assert!(!proven_keyless("gpubox", false, true, Discover::Openai, &host), "a key was sent and served");
        assert!(!proven_keyless("gpubox", false, false, Discover::Off, &host), "unprobed proves nothing");
        // Nothing to record where no key is derived: a local address.
        assert!(!proven_keyless("lan", false, false, Discover::Openai, &ep("lan", "http://192.168.1.5:8000/v1")));
        // OpenRouter lists models publicly but its chat wants the key.
        let or = ep("openrouter", "");
        assert!(!proven_keyless("openrouter", false, false, Discover::Openai, &or));
        let or2 = ep("openrouter-2", "https://openrouter.ai/api/v1");
        assert!(!proven_keyless("openrouter-2", false, false, Discover::Openai, &or2));
    }

    #[test]
    fn url_candidates_forgive_a_missing_scheme_and_v1() {
        assert_eq!(url_candidates(" 192.168.1.5:8000 "), ["http://192.168.1.5:8000/v1", "http://192.168.1.5:8000"]);
        assert_eq!(url_candidates("https://box.example/v1/"), ["https://box.example/v1"]);
        let gemini = "https://generativelanguage.googleapis.com/v1beta/openai";
        assert_eq!(url_candidates(gemini), [format!("{gemini}/v1"), gemini.to_string()]);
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

    fn cfg(toml: &str) -> Config {
        let c: Config = toml::from_str(toml).unwrap();
        c.check_providers().unwrap();
        c
    }

    /// The issue's config: a keyless router on the LAN (#563).
    const KEYLESS_LAN: &str = "[providers.local]\nbase_url = \"http://100.84.116.80:8888/v1\"\napi_key_secret = \"\"\n";

    #[test]
    fn needs_setup_asks_whether_any_endpoint_serves() {
        // The selection (the default `openrouter/free`) cannot serve — the
        // machine has no key for it — but the keyless provider can, so the
        // machine is set up and the setup box stays shut (#563).
        assert!(!needs_setup(&cfg(KEYLESS_LAN)));
        // What the box wrote for a LAN url before ADR 0103: no key line. A LAN
        // server needs no key, so this machine is set up too.
        assert!(!needs_setup(&cfg("[providers.local]\nbase_url = \"http://192.168.1.5:8000/v1\"\n")));
        // A fresh machine: nothing declared, the default endpoint needs a key.
        assert!(needs_setup(&cfg("")));
        // A provider whose declared key does not resolve is no way to reach a
        // model: the key must still be set, and the box is the guided path.
        let keyed = cfg(
            "[providers.box]\nbase_url = \"https://box.example/v1\"\napi_key_secret = \"CONSTRUCT_TEST_UNSET_KEY\"\n",
        );
        assert!(needs_setup(&keyed));
        // A local default endpoint serves without a key (#516), as does a
        // keyless provider whatever the selection says.
        assert!(!needs_setup(&cfg("base_url = \"http://127.0.0.1:8080/v1\"\n")));
        assert!(!needs_setup(&cfg(
            "model = \"x\"\n[providers.lan]\nbase_url = \"http://10.0.0.5/v1\"\napi_key_secret = \"\"\n"
        )));
    }

    #[test]
    fn fallback_model_is_the_first_model_whose_endpoint_serves() {
        // The issue's config plus the provider's list: the session lands on it.
        let mut c = cfg(KEYLESS_LAN);
        c.set_discovered(
            "local",
            [("qwen3".to_string(), ModelEntry::default())].into_iter().collect(),
            Reach::default(),
        );
        assert_eq!(fallback_model(&c).as_deref(), Some("local/qwen3"));
        // Catalog order: the top-level list first, then each provider's.
        let both = cfg("api_key_secret = \"\"\n[models.mine]\n");
        assert_eq!(fallback_model(&both).as_deref(), Some("mine"));
        // An unreachable provider's models are skipped, not fatal: `a` needs a
        // key that does not resolve, `local` serves without one.
        let mixed = cfg(
            "[providers.a]\nbase_url = \"https://a.example/v1\"\napi_key_secret = \"CONSTRUCT_TEST_UNSET_KEY\"\n[providers.a.models.remote]\n\
             [providers.local]\nbase_url = \"http://100.84.116.80:8888/v1\"\napi_key_secret = \"\"\n[providers.local.models.qwen3]\n",
        );
        assert_eq!(fallback_model(&mixed).as_deref(), Some("local/qwen3"));
        // Nothing listed anywhere: no landing, and that is setup's territory.
        assert_eq!(fallback_model(&cfg(KEYLESS_LAN)), None);
        assert_eq!(fallback_model(&cfg("")), None);
    }
}
