//! OAuth 2.1 / PKCE for remote HTTP MCP servers (#520). The design choice:
//! tokens are a JSON bundle in `secretspec` / the OS keyring (never config),
//! discovery + DCR + loopback exchange live in `oauth::{discovery,flow,pkce}`,
//! and `HttpAuth` refreshes once on `401` so transports see only `headers()`.

mod discovery;
mod flow;
mod pkce;

use crate::config::McpServer;
use anyhow::{Context, Result, bail};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::time::Duration;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TokenSet {
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_endpoint: Option<String>,
}

impl TokenSet {
    /// Expired (with a 30s safety margin) once `expires_at` is reached.
    pub fn is_expired(&self, now_secs: u64) -> bool {
        self.expires_at.is_some_and(|exp| now_secs.saturating_add(30) >= exp)
    }
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// Load a stored token bundle; a bare non-JSON value is treated as an access token.
pub fn load_tokens(secret_name: &str) -> Option<TokenSet> {
    let raw = crate::secrets::optional(secret_name)?;
    if let Ok(tokens) = serde_json::from_str::<TokenSet>(&raw) {
        return Some(tokens);
    }
    if !raw.trim().is_empty() {
        return Some(TokenSet { access_token: raw.trim().to_string(), ..Default::default() });
    }
    None
}

/// Store a token bundle as compact JSON via `secrets::set`.
pub fn save_tokens(secret_name: &str, tokens: &TokenSet) -> Result<()> {
    let json = serde_json::to_string(tokens).context("serializing OAuth token bundle")?;
    crate::secrets::set(secret_name, &json)
}

/// Current access token for `server`, refreshing when expired or forced.
pub async fn bearer_token(
    client: &reqwest::Client,
    server_name: &str,
    cfg: &McpServer,
    force_refresh: bool,
) -> Result<String> {
    let oauth =
        cfg.oauth.as_ref().ok_or_else(|| anyhow::anyhow!("MCP server {server_name:?} has no [oauth] config"))?;
    let secret_name = oauth.secret_name(server_name);
    let mut tokens = load_tokens(&secret_name).ok_or_else(|| {
        anyhow::anyhow!(
            "MCP OAuth token for {server_name:?} ({secret_name}) is not set; run `construct mcp auth {server_name}`"
        )
    })?;
    if force_refresh || tokens.is_expired(now_secs()) {
        if let Some(refresh_token) = tokens.refresh_token.clone() {
            let token_endpoint = match &tokens.token_endpoint {
                Some(ep) if !ep.trim().is_empty() => ep.clone(),
                _ => discovery::discover(client, cfg.url.trim(), oauth).await?.0.token_endpoint,
            };
            let client_id = oauth.client_id.as_deref().filter(|s| !s.is_empty()).or(tokens.client_id.as_deref());
            let fresh =
                flow::exchange_refresh(client, &token_endpoint, client_id, &refresh_token, cfg.url.trim()).await?;
            tokens.access_token = fresh.access_token;
            if fresh.refresh_token.is_some() {
                tokens.refresh_token = fresh.refresh_token;
            }
            tokens.expires_at = fresh.expires_in.map(|s| now_secs().saturating_add(s));
            tokens.token_endpoint = Some(token_endpoint);
            // Best effort: env-only / read-only stores still complete this request.
            let _ = save_tokens(&secret_name, &tokens);
        } else if force_refresh {
            bail!(
                "MCP OAuth token for {server_name:?} was rejected (401) and has no refresh_token; run `construct mcp auth {server_name}`"
            );
        }
    }
    Ok(tokens.access_token)
}

/// Run the interactive PKCE flow, calling `open_url` with the authorization
/// URL (the CLI prints it and may open a browser), then store nothing itself:
/// the caller persists the returned `TokenSet`.
pub async fn authorize_with_handler<F, Fut>(
    client: &reqwest::Client,
    server_name: &str,
    cfg: &McpServer,
    timeout: Duration,
    open_url: F,
) -> Result<TokenSet>
where
    F: FnOnce(String) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    if !cfg.is_http() {
        bail!("MCP server {server_name:?} is not a remote `url` server; OAuth requires a URL");
    }
    let oauth = cfg.oauth.as_ref().context("MCP server has no [oauth] config")?;
    let url = cfg.url.trim().to_string();
    let (meta, scopes) = discovery::discover(client, &url, oauth).await?;
    let callback = flow::CallbackListener::bind(oauth.redirect_port).await?;
    let client_id = match oauth.client_id.as_deref().filter(|s| !s.is_empty()) {
        Some(id) => id.to_string(),
        None => match meta.registration_endpoint.as_deref().filter(|s| !s.is_empty()) {
            Some(ep) => discovery::register_client(client, ep, &callback.redirect_uri).await?,
            None => bail!(
                "OAuth authorization server has no registration endpoint; set [mcp.{server_name}.oauth] client_id = \"...\""
            ),
        },
    };
    let verifier = pkce::random_token(32)?;
    let challenge = pkce::code_challenge_s256(&verifier);
    let state = pkce::random_token(16)?;
    let mut params = vec![
        ("response_type", "code".to_string()),
        ("client_id", client_id.clone()),
        ("redirect_uri", callback.redirect_uri.clone()),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256".to_string()),
        ("state", state.clone()),
        ("resource", url.clone()),
    ];
    if !scopes.is_empty() {
        params.push(("scope", scopes.join(" ")));
    }
    let auth_url = format!(
        "{}?{}",
        meta.authorization_endpoint,
        pkce::form_encode(&params.iter().map(|(k, v)| (*k, v.as_str())).collect::<Vec<_>>())
    );
    open_url(auth_url).await?;
    let redirect_uri = callback.redirect_uri.clone();
    let code = callback.wait_for_code(&state, timeout).await?;
    let resp =
        flow::exchange_code(client, &meta.token_endpoint, &client_id, &code, &redirect_uri, &verifier, &url).await?;
    Ok(TokenSet {
        access_token: resp.access_token,
        refresh_token: resp.refresh_token,
        expires_at: resp.expires_in.map(|s| now_secs().saturating_add(s)),
        client_id: Some(client_id),
        token_endpoint: Some(meta.token_endpoint),
    })
}

struct OAuthState {
    server: String,
    cfg: McpServer,
    current: Mutex<String>,
    refresh_lock: tokio::sync::Mutex<()>,
}

/// Per-connection auth: static `base` headers plus an optional OAuth token
/// refreshed once on `401` under a lock so concurrent calls refresh together.
pub(crate) struct HttpAuth {
    base: HeaderMap,
    oauth: Option<OAuthState>,
}

impl HttpAuth {
    pub(crate) async fn new(client: &reqwest::Client, server: &str, cfg: &McpServer, base: HeaderMap) -> Result<Self> {
        if cfg.oauth.is_some() {
            let token = bearer_token(client, server, cfg, false).await?;
            Ok(Self {
                base,
                oauth: Some(OAuthState {
                    server: server.to_string(),
                    cfg: cfg.clone(),
                    current: Mutex::new(token),
                    refresh_lock: tokio::sync::Mutex::new(()),
                }),
            })
        } else {
            Ok(Self { base, oauth: None })
        }
    }

    pub(crate) fn headers(&self) -> HeaderMap {
        let mut map = self.base.clone();
        if let Some(state) = &self.oauth {
            let token = state.current.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Ok(mut value) = HeaderValue::from_str(&format!("Bearer {token}")) {
                value.set_sensitive(true);
                map.insert(AUTHORIZATION, value);
            }
        }
        map
    }

    /// Refresh after a `401`; `Ok(true)` when the current token changed
    /// (by this call or a concurrent one) and the request should be retried.
    pub(crate) async fn refresh_on_401(
        &self,
        client: &reqwest::Client,
        sent_auth: Option<&HeaderValue>,
    ) -> Result<bool> {
        let Some(state) = &self.oauth else { return Ok(false) };
        let _guard = state.refresh_lock.lock().await;
        let current = state.current.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let sent = sent_auth.and_then(|v| v.to_str().ok()).unwrap_or("");
        if sent != format!("Bearer {current}") {
            return Ok(true);
        }
        let token = bearer_token(client, &state.server, &state.cfg, true).await?;
        *state.current.lock().unwrap_or_else(|e| e.into_inner()) = token;
        Ok(true)
    }
}
