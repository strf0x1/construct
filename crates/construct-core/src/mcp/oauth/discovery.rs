//! OAuth discovery: RFC 9728 protected-resource metadata, RFC 8414
//! authorization-server metadata, and RFC 7591 dynamic client registration.
//! The design choice: try well-known URL candidates in the spec's order and
//! accept the first `200` JSON, so path-scoped issuers work without extra config.

use crate::config::McpOAuth;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

#[derive(Debug, Default, Deserialize)]
struct ProtectedResourceMeta {
    #[serde(default)]
    authorization_servers: Vec<String>,
    #[serde(default)]
    scopes_supported: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AuthServerMeta {
    #[serde(default)]
    #[expect(dead_code, reason = "parsed for completeness; discovery uses the requested issuer URL")]
    pub issuer: Option<String>,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    #[serde(default)]
    pub registration_endpoint: Option<String>,
    #[serde(default)]
    pub code_challenge_methods_supported: Vec<String>,
}

fn origin(url: &reqwest::Url) -> String {
    let host = url.host_str().unwrap_or("");
    match url.port() {
        Some(p) => format!("{}://{host}:{p}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    }
}

/// RFC 9728 candidate URLs: path-scoped first, then bare.
pub fn resource_metadata_urls(mcp_url: &str) -> Vec<String> {
    let Ok(parsed) = reqwest::Url::parse(mcp_url.trim()) else { return vec![] };
    let mut out = vec![];
    let path = parsed.path().trim_end_matches('/');
    if !path.is_empty() {
        out.push(format!("{}/.well-known/oauth-protected-resource{path}", origin(&parsed)));
    }
    out.push(format!("{}/.well-known/oauth-protected-resource", origin(&parsed)));
    out
}

/// RFC 8414 candidate URLs for an issuer with or without a path.
pub fn authorization_server_urls(issuer: &str) -> Vec<String> {
    let Ok(parsed) = reqwest::Url::parse(issuer.trim()) else { return vec![] };
    let base = origin(&parsed);
    let path = parsed.path().trim_matches('/');
    if path.is_empty() {
        vec![
            format!("{base}/.well-known/oauth-authorization-server"),
            format!("{base}/.well-known/openid-configuration"),
        ]
    } else {
        vec![
            format!("{base}/.well-known/oauth-authorization-server/{path}"),
            format!("{base}/.well-known/openid-configuration/{path}"),
            format!("{base}/{path}/.well-known/openid-configuration"),
        ]
    }
}

/// Extract `resource_metadata="..."` from a `WWW-Authenticate` value.
pub fn parse_resource_metadata_header(value: &str) -> Option<String> {
    let idx = value.to_ascii_lowercase().find("resource_metadata=")? + "resource_metadata=".len();
    let rest = value.get(idx..)?;
    let end = rest.find([',', ' ', '\t']).unwrap_or(rest.len());
    let v = rest.get(..end)?.trim().trim_matches('"');
    (!v.is_empty()).then(|| v.to_string())
}

async fn fetch_json<T: for<'de> Deserialize<'de>>(client: &reqwest::Client, url: &str) -> Option<T> {
    let res = client.get(url).send().await.ok()?;
    if !res.status().is_success() {
        return None;
    }
    res.json::<T>().await.ok()
}

async fn fetch_www_authenticate(client: &reqwest::Client, url: &str) -> Option<String> {
    let res = client.get(url).send().await.ok()?;
    if res.status() == reqwest::StatusCode::UNAUTHORIZED {
        res.headers().get(reqwest::header::WWW_AUTHENTICATE).and_then(|v| v.to_str().ok()).map(str::to_string)
    } else {
        None
    }
}

async fn discover_from_url(
    client: &reqwest::Client,
    mcp_url: &str,
    oauth: &McpOAuth,
) -> Result<(AuthServerMeta, Vec<String>)> {
    let mut issuer = oauth.issuer.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let mut scopes = oauth.scopes.clone();
    if issuer.is_none() {
        // A 401 may name the metadata URL directly (RFC 9728 §5).
        if let Some(www) = fetch_www_authenticate(client, mcp_url).await
            && let Some(meta_url) = parse_resource_metadata_header(&www)
            && let Some(meta) = fetch_json::<ProtectedResourceMeta>(client, &meta_url).await
        {
            if let Some(first) = meta.authorization_servers.first() {
                issuer = Some(first.clone());
            }
            if scopes.is_empty() {
                scopes = meta.scopes_supported;
            }
        }
        if issuer.is_none() {
            for candidate in resource_metadata_urls(mcp_url) {
                if let Some(meta) = fetch_json::<ProtectedResourceMeta>(client, &candidate).await {
                    if let Some(first) = meta.authorization_servers.first() {
                        issuer = Some(first.clone());
                    }
                    if scopes.is_empty() {
                        scopes = meta.scopes_supported;
                    }
                    break;
                }
            }
        }
    }
    let issuer = issuer.unwrap_or_else(|| {
        reqwest::Url::parse(mcp_url.trim()).map(|u| origin(&u)).unwrap_or_else(|_| mcp_url.trim().to_string())
    });
    for candidate in authorization_server_urls(&issuer) {
        if let Some(meta) = fetch_json::<AuthServerMeta>(client, &candidate).await {
            if !meta.code_challenge_methods_supported.is_empty()
                && !meta.code_challenge_methods_supported.iter().any(|m| m == "S256")
            {
                bail!("OAuth authorization server does not support PKCE S256");
            }
            return Ok((meta, scopes));
        }
    }
    bail!("no OAuth authorization server metadata found for issuer {issuer:?}");
}

/// Discover authorization-server metadata and requested scopes for `mcp_url`.
pub async fn discover(
    client: &reqwest::Client,
    mcp_url: &str,
    oauth: &McpOAuth,
) -> Result<(AuthServerMeta, Vec<String>)> {
    discover_from_url(client, mcp_url, oauth).await
}

/// Register a public client (RFC 7591) and return its `client_id`.
pub async fn register_client(
    client: &reqwest::Client,
    registration_endpoint: &str,
    redirect_uri: &str,
) -> Result<String> {
    let res = client
        .post(registration_endpoint)
        .json(&serde_json::json!({
            "client_name": "construct",
            "redirect_uris": [redirect_uri],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        }))
        .send()
        .await
        .with_context(|| format!("registering OAuth client at {registration_endpoint}"))?;
    ensure!(res.status().is_success(), "OAuth client registration failed with {}", res.status());
    let v: serde_json::Value = res.json().await.context("reading OAuth client registration response")?;
    v["client_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .context("OAuth client registration response had no client_id")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_resource_metadata_header() {
        assert_eq!(
            parse_resource_metadata_header(
                r#"Bearer error="x", resource_metadata="https://h/.well-known/oauth-protected-resource/mcp""#
            )
            .as_deref(),
            Some("https://h/.well-known/oauth-protected-resource/mcp")
        );
        assert_eq!(
            parse_resource_metadata_header("Bearer resource_metadata=https://h/meta").as_deref(),
            Some("https://h/meta")
        );
        assert_eq!(parse_resource_metadata_header("Bearer realm=\"x\""), None);
    }

    #[test]
    fn well_known_url_builders() {
        assert_eq!(
            resource_metadata_urls("https://h:8443/mcp"),
            [
                "https://h:8443/.well-known/oauth-protected-resource/mcp".to_string(),
                "https://h:8443/.well-known/oauth-protected-resource".to_string(),
            ]
        );
        assert_eq!(resource_metadata_urls("https://h"), ["https://h/.well-known/oauth-protected-resource".to_string()]);
        assert_eq!(
            authorization_server_urls("https://auth.example/tenant"),
            [
                "https://auth.example/.well-known/oauth-authorization-server/tenant".to_string(),
                "https://auth.example/.well-known/openid-configuration/tenant".to_string(),
                "https://auth.example/tenant/.well-known/openid-configuration".to_string(),
            ]
        );
        assert_eq!(
            authorization_server_urls("https://auth.example"),
            [
                "https://auth.example/.well-known/oauth-authorization-server".to_string(),
                "https://auth.example/.well-known/openid-configuration".to_string(),
            ]
        );
    }
}
