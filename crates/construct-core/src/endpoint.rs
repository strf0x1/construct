//! Where a model request goes: one endpoint's url, key, headers and dialect.
//!
//! The design choice (ADR 0027): an `Endpoint` is computed, never stored.
//! `Config` keeps what the user declared, and `Config::endpoint` resolves the
//! selected model against it on each call, so a model switch never has
//! anything to restore and nothing can go stale. Which key an endpoint gets is
//! decided here and nowhere else.
//!
//! This module sits below `config`, `providers` and `models` (ADR 0057): it
//! owns the endpoint wire settings (`ProviderConfig`, and in `wire` the
//! `Dialect`, `CacheMode`, `Reasoning` and `Effort` it holds) and depends only
//! on `secrets`, never back on config resolution.

mod wire;

use anyhow::{Result, bail};
use std::collections::BTreeMap;
use std::time::Duration;
pub use wire::{CacheMode, Dialect, Effort, ProviderConfig, Reasoning};

/// The name of the top-level endpoint: the provider the top-level `base_url`,
/// `api_key_secret` and `[models.*]` declare.
pub const DEFAULT: &str = "default";

/// Default `[provider] idle_timeout` and `first_byte_timeout`, in seconds.
const IDLE_SECS: u64 = 120;
const FIRST_BYTE_SECS: u64 = 600;

/// The host of a url: scheme, port and path stripped (`https://x.ai/v1` ->
/// `x.ai`). A bracketed IPv6 address keeps its brackets.
pub fn host_of(url: &str) -> String {
    let host = url.split_once("://").map_or(url, |(_, r)| r).split('/').next().unwrap_or_default();
    host.rsplit_once(':').filter(|(h, _)| !h.ends_with(':')).map_or(host, |(h, _)| h).to_string()
}

/// Whether `url` names this machine, where a server usually takes no key.
pub fn loopback(url: &str) -> bool {
    let host = host_of(url);
    matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]") || host.ends_with(".localhost")
}

/// Whether `url` names OpenRouter itself: the one endpoint `OPENROUTER_API_KEY`
/// is the key for, and the one place an error may offer it (#516).
pub fn is_openrouter(url: &str) -> bool {
    let host = host_of(url).to_ascii_lowercase();
    host == "openrouter.ai" || host.ends_with(".openrouter.ai")
}

/// Whether `url` names a local machine: loopback, or an address that does not
/// route to the public internet (RFC1918, link-local, the CGNAT space tailnets
/// use, IPv6 unique-local). A server there usually takes no key, so a config
/// that declares no key gets none (#516). Hostnames are not guessed: only
/// what parses as an address counts.
pub fn local(url: &str) -> bool {
    if loopback(url) {
        return true;
    }
    let host = host_of(url);
    let bare = host.trim_matches(|c| c == '[' || c == ']');
    match bare.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v4)) => v4.is_private() || v4.is_link_local() || is_cgnat(v4),
        Ok(std::net::IpAddr::V6(v6)) => v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local(),
        Err(_) => false,
    }
}

/// The CGNAT space (100.64.0.0/10) tailnets like Tailscale draw addresses
/// from: not RFC1918-private, but it never routes to the public internet.
fn is_cgnat(v4: std::net::Ipv4Addr) -> bool {
    let o = v4.octets();
    o[0] == 100 && (o[1] & 0xC0) == 0x40
}

#[derive(Debug, Clone, PartialEq)]
pub struct Endpoint {
    /// The provider: `default` for the top-level fields.
    pub name: String,
    /// Up to and including `/v1`, without a trailing slash.
    pub base_url: String,
    /// The secret holding this endpoint's key; empty means none is declared.
    api_key_secret: String,
    /// Extra headers sent with every request to this endpoint.
    pub headers: BTreeMap<String, String>,
    provider: ProviderConfig,
    /// Whether the key may come from `OPENROUTER_API_KEY` when the declared
    /// secret doesn't resolve: the top-level endpoint's old convenience, never
    /// granted to an endpoint a model entry moved to.
    fallback: bool,
}

impl Endpoint {
    /// The top-level endpoint, as `config.toml` declares it. Its key may fall
    /// back to `OPENROUTER_API_KEY` when a non-empty secret doesn't resolve.
    pub fn declared(
        base_url: &str,
        api_key_secret: &str,
        headers: BTreeMap<String, String>,
        provider: ProviderConfig,
    ) -> Self {
        Self {
            name: DEFAULT.to_string(),
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key_secret: api_key_secret.to_string(),
            headers,
            provider,
            fallback: true,
        }
    }

    /// A named provider's endpoint. Its key is its own secret, never a
    /// fallback.
    pub fn named(
        name: &str,
        base_url: &str,
        api_key_secret: &str,
        headers: BTreeMap<String, String>,
        provider: ProviderConfig,
    ) -> Self {
        let base_url = base_url.trim_end_matches('/').to_string();
        Self {
            name: name.to_string(),
            base_url,
            api_key_secret: api_key_secret.into(),
            headers,
            provider,
            fallback: false,
        }
    }

    /// The endpoint a model entry names: it takes only its own secret, and
    /// none of this endpoint's headers (they may carry its credential) or
    /// dialect (it is about this host). The key fallback stays only if the
    /// url is this one's.
    pub fn moved(&self, base_url: &str, api_key_secret: &str) -> Self {
        let base_url = base_url.trim_end_matches('/').to_string();
        Self {
            name: self.name.clone(),
            fallback: self.fallback && base_url == self.base_url,
            base_url,
            api_key_secret: api_key_secret.to_string(),
            headers: BTreeMap::new(),
            provider: ProviderConfig::default(),
        }
    }

    /// Apply a catalog entry's overrides on top of this endpoint: moving hosts
    /// drops headers and dialect (so credentials never leak across hosts),
    /// otherwise a non-empty secret replaces only the secret; explicit dialect
    /// or cache settings override the resulting endpoint's wire profile.
    pub fn with_model_overrides(
        &self,
        base_url: &str,
        api_key_secret: &str,
        dialect: Option<Dialect>,
        cache: Option<CacheMode>,
    ) -> Self {
        let mut ep = if !base_url.is_empty() {
            // A key found for one host is never sent to another.
            self.moved(base_url, api_key_secret)
        } else if !api_key_secret.is_empty() {
            let mut ep = self.clone();
            ep.api_key_secret = api_key_secret.to_string();
            ep
        } else {
            self.clone()
        };
        if let Some(d) = dialect {
            ep.provider.dialect = d;
        }
        if let Some(c) = cache {
            ep.provider.cache = c;
        }
        ep
    }

    /// The declared secret name, or `None` when this endpoint is keyless.
    pub fn key_secret(&self) -> Option<&str> {
        (!self.api_key_secret.is_empty()).then_some(self.api_key_secret.as_str())
    }

    /// The resolved wire dialect (`Dialect::Auto` resolved against `base_url`),
    /// cache mode and reasoning policy for requests to this endpoint.
    pub fn wire_dialect(&self) -> (Dialect, CacheMode, Reasoning) {
        (self.provider.resolve_dialect(&self.base_url), self.provider.cache, self.provider.reasoning)
    }

    /// The main loop's reasoning effort and whether the server switches
    /// thinking in its chat template (ADR 0082).
    pub fn thinking(&self) -> (Effort, bool) {
        (self.provider.reasoning_effort, self.provider.template_thinking)
    }

    /// Full wire configuration for this endpoint.
    pub fn provider_config(&self) -> &ProviderConfig {
        &self.provider
    }

    /// Whether opt-in prose/XML tool-call salvage is enabled on this endpoint.
    pub fn salvage_tool_calls(&self) -> bool {
        self.provider.salvage_tool_calls
    }

    /// How long a request may wait for its response and first bytes.
    pub fn first_byte_timeout(&self) -> Duration {
        Duration::from_secs(self.provider.first_byte_timeout.unwrap_or(FIRST_BYTE_SECS))
    }

    /// How long an open response stream may stay quiet between chunks.
    pub fn idle_timeout(&self) -> Duration {
        Duration::from_secs(self.provider.idle_timeout.unwrap_or(IDLE_SECS))
    }

    /// What an error from this endpoint starts with: nothing for `default`
    /// (its errors read as they always have), else the provider, its url and
    /// which key went with the request.
    pub fn error_prefix(&self) -> String {
        if self.name == DEFAULT {
            return String::new();
        }
        let key = match self.key_secret() {
            None => "no key".into(),
            Some(s) => format!("key {s}"),
        };
        format!("{} ({}, {key}): ", self.name, self.base_url)
    }

    /// The key for a session in this process: the keyring and environment.
    /// No secret declared means keyless, never the fallback; the OpenRouter
    /// fallback is OpenRouter's alone, so a key found under its name is never
    /// offered to another host (#516).
    pub fn key(&self) -> Option<String> {
        match (self.key_secret(), self.fallback) {
            (None, _) => None,
            (Some(s), true) if is_openrouter(&self.base_url) => crate::secrets::api_key(s),
            (Some(s), _) => crate::secrets::get(s),
        }
    }

    /// `key`, unless a secret is declared and nothing resolved: then nothing
    /// is sent, and the error names the secret (and the provider, if named).
    /// A local default endpoint is the exception: pointing `base_url` /
    /// `CONSTRUCT_BASE_URL` at a server on this machine or the LAN needs no
    /// `api_key_secret = ""` and no error, so it goes keyless instead (#516).
    /// A key that does resolve is still sent.
    pub fn require(&self, key: Option<String>) -> Result<Option<String>> {
        if key.is_none()
            && let Some(secret) = self.key_secret()
        {
            if self.name == DEFAULT && local(&self.base_url) {
                return Ok(None);
            }
            let name = &self.name;
            if name == DEFAULT {
                bail!(crate::secrets::missing_key(secret, is_openrouter(&self.base_url)));
            }
            bail!(
                "{name}: no API key: set {secret} (or construct secrets set {secret}); \
                 for a keyless endpoint set api_key_secret = \"\" under [providers.{name}]"
            );
        }
        Ok(key)
    }

    /// Whether a client for this endpoint would build: no secret declared
    /// (keyless), the declared secret resolves, or it is the `default`
    /// endpoint on a local machine, which serves without a key (#516). The
    /// server's liveness is not asked — this is the credential half of
    /// whether requests can go here (#563).
    pub fn reachable(&self) -> bool {
        self.require(self.key()).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declared() -> Endpoint {
        let headers = [("X-Title".to_string(), "c".to_string())].into();
        let provider = ProviderConfig { dialect: Dialect::OpenRouter, ..ProviderConfig::default() };
        Endpoint::declared("https://main.example/v1/", "MAIN_KEY", headers, provider)
    }

    #[test]
    fn another_host_keeps_nothing_of_this_one() {
        let main = declared();
        assert_eq!(main.base_url, "https://main.example/v1");
        let other = main.moved("http://127.0.0.1:8080/v1/", "");
        assert_eq!(other.base_url, "http://127.0.0.1:8080/v1");
        assert!(other.headers.is_empty() && other.provider == ProviderConfig::default());
        assert_eq!(other.key(), None, "no secret on another host means no key, not the fallback");
    }

    #[test]
    fn only_the_declared_host_keeps_the_fallback() {
        let main = declared();
        assert!(main.moved("https://main.example/v1/", "OTHER_KEY").fallback);
        assert!(!main.moved("https://else.example/v1", "OTHER_KEY").fallback);
    }

    #[test]
    fn a_declared_secret_that_resolves_to_nothing_is_an_error() {
        let ep = declared().moved("http://x/v1", "CONSTRUCT_TEST_UNSET_KEY");
        assert!(ep.require(None).unwrap_err().to_string().contains("CONSTRUCT_TEST_UNSET_KEY"));
        assert_eq!(ep.moved("http://y/v1", "").require(None).unwrap(), None, "keyless is fine");
    }

    #[test]
    fn a_local_default_endpoint_goes_keyless_instead_of_erroring() {
        // #516: pointing the top-level base_url at a server on this machine or
        // the LAN needs no api_key_secret = "" and no error.
        let loopback = Endpoint::declared(
            "http://127.0.0.1:8080/v1",
            "OPENAI_API_KEY",
            BTreeMap::new(),
            ProviderConfig::default(),
        );
        assert_eq!(loopback.require(None).unwrap(), None, "loopback, no key: keyless");
        let lan =
            Endpoint::declared("http://192.168.1.50/v1", "OPENAI_API_KEY", BTreeMap::new(), ProviderConfig::default());
        assert_eq!(lan.require(None).unwrap(), None, "LAN, no key: keyless");
        // A key that resolves is still sent.
        assert_eq!(loopback.require(Some("k".into())).unwrap(), Some("k".into()));
        // Off this machine with no key: still an error.
        let remote =
            Endpoint::declared("https://api.example.com/v1", "MY_KEY", BTreeMap::new(), ProviderConfig::default());
        assert!(remote.require(None).is_err(), "a public endpoint with no key still errors");
    }

    #[test]
    fn reachable_is_the_credential_half_of_serving() {
        // #563: setup and landing ask whether a client would build, not
        // whether the server answers.
        let keyless = Endpoint::declared("https://api.example.com/v1", "", BTreeMap::new(), ProviderConfig::default());
        assert!(keyless.reachable(), "no secret declared: keyless");
        let unset = "CONSTRUCT_TEST_UNSET_KEY";
        let remote =
            Endpoint::declared("https://api.example.com/v1", unset, BTreeMap::new(), ProviderConfig::default());
        assert!(!remote.reachable(), "a secret that resolves to nothing cannot serve");
        let loopback =
            Endpoint::declared("http://127.0.0.1:8080/v1", unset, BTreeMap::new(), ProviderConfig::default());
        assert!(loopback.reachable(), "the local default endpoint serves without a key (#516)");
    }

    #[test]
    fn loopback_hosts() {
        for u in ["http://127.0.0.1:8000/v1", "http://localhost/v1", "http://[::1]:8080/v1", "http://ai.localhost/v1"] {
            assert!(loopback(u), "{u}");
        }
        for u in ["http://10.0.0.5:8000/v1", "https://openrouter.ai/api/v1", "http://127.0.0.1.evil.example/v1"] {
            assert!(!loopback(u), "{u}");
        }
    }

    #[test]
    fn local_covers_addresses_that_never_route_publicly() {
        for u in [
            "http://127.0.0.1:8000/v1",
            "http://localhost/v1",
            "http://[::1]:8080/v1",
            "http://ai.localhost/v1",
            "http://10.0.0.5:8000/v1",
            "http://172.16.3.9/v1",
            "http://192.168.1.50:1234/v1",
            "http://169.254.10.10/v1",
            "http://100.64.0.1/v1",
            "http://100.115.92.2/v1",
            "http://100.127.255.255/v1",
            "http://[fd00::5]:8080/v1",
        ] {
            assert!(local(u), "{u}");
        }
        for u in [
            "https://openrouter.ai/api/v1",
            "https://api.openai.com/v1",
            "http://127.0.0.1.evil.example/v1",
            "http://8.8.8.8/v1",
            "http://box.internal.example/v1",
            "http://100.63.255.255/v1",
            "http://100.128.0.1/v1",
        ] {
            assert!(!local(u), "{u}");
        }
    }

    #[test]
    fn only_openrouter_ai_is_openrouter() {
        for u in ["https://openrouter.ai/api/v1", "https://openrouter.ai", "https://api.openrouter.ai/v1"] {
            assert!(is_openrouter(u), "{u}");
        }
        for u in ["https://openrouter.ai.evil.example/v1", "https://evil.example/openrouter.ai", "http://10.0.0.5/v1"] {
            assert!(!is_openrouter(u), "{u}");
        }
    }

    #[test]
    fn the_openrouter_fallback_never_leaves_openrouter() {
        // A key stored under OPENROUTER_API_KEY is offered to OpenRouter and
        // to no other host, whatever secret the endpoint declares (#516). The
        // declared name is one nothing sets, so only the fallback can answer.
        let key = "CONSTRUCT_TEST_UNSET_KEY";
        // Test-only env mutation; the name is the fallback's own, and the
        // tests around it read no environment (the overlay tests use their
        // own unique name).
        unsafe { std::env::set_var("OPENROUTER_API_KEY", "orou-test") };
        let or = Endpoint::declared("https://openrouter.ai/api/v1", key, BTreeMap::new(), ProviderConfig::default());
        assert_eq!(or.key().as_deref(), Some("orou-test"), "OpenRouter takes the fallback");
        let other = Endpoint::declared("https://internal.example/v1", key, BTreeMap::new(), ProviderConfig::default());
        assert_eq!(other.key(), None, "another host gets only its own secret");
        unsafe { std::env::remove_var("OPENROUTER_API_KEY") };
    }

    #[test]
    fn a_missing_key_error_blames_only_the_configured_provider() {
        let or =
            Endpoint::declared("https://openrouter.ai/api/v1", "MY_KEY", BTreeMap::new(), ProviderConfig::default());
        let err = or.require(None).unwrap_err().to_string();
        assert!(err.contains("MY_KEY or OPENROUTER_API_KEY"), "{err}");
        let other =
            Endpoint::declared("https://internal.example/v1", "MY_KEY", BTreeMap::new(), ProviderConfig::default());
        let err = other.require(None).unwrap_err().to_string();
        assert!(err.contains("set MY_KEY"), "{err}");
        assert!(!err.contains("OPENROUTER_API_KEY"), "a non-OpenRouter endpoint must not mention OpenRouter: {err}");
    }

    #[test]
    fn wire_dialect_and_timeouts_apply_defaults_and_overrides() {
        let ep = Endpoint::declared("https://openrouter.ai/api/v1/", "", BTreeMap::new(), ProviderConfig::default());
        assert_eq!(ep.key_secret(), None);
        assert_eq!(ep.wire_dialect(), (Dialect::OpenRouter, CacheMode::Auto, Reasoning::Echo));
        assert_eq!(ep.first_byte_timeout(), Duration::from_secs(FIRST_BYTE_SECS));
        assert_eq!(ep.idle_timeout(), Duration::from_secs(IDLE_SECS));

        let custom = ep.with_model_overrides("", "CUSTOM_KEY", Some(Dialect::OpenAi), Some(CacheMode::Off));
        assert_eq!(custom.key_secret(), Some("CUSTOM_KEY"));
        assert_eq!(custom.wire_dialect(), (Dialect::OpenAi, CacheMode::Off, Reasoning::Echo));
    }
}
