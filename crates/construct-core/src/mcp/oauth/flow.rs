//! Loopback callback listener and token-endpoint exchanges for OAuth 2.1.
//! The design choice: the listener accepts only `/callback` and verifies
//! `state` before returning a code, so stray requests (favicon, probes) are
//! harmless and a mismatched callback never exchanges a code.

use super::pkce::{form_encode, parse_query};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Debug, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_in: Option<u64>,
}

/// Loopback HTTP listener that receives the authorization code.
pub struct CallbackListener {
    listener: tokio::net::TcpListener,
    pub redirect_uri: String,
}

impl CallbackListener {
    /// Bind `127.0.0.1:<port>` (ephemeral when `port` is `None`).
    pub async fn bind(port: Option<u16>) -> Result<Self> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port.unwrap_or(0)))
            .await
            .context("binding OAuth loopback callback listener")?;
        let addr = listener.local_addr().context("loopback callback local address")?;
        Ok(Self { listener, redirect_uri: format!("http://127.0.0.1:{}/callback", addr.port()) })
    }

    /// Wait for one `/callback` request and return its `code`.
    pub async fn wait_for_code(self, expected_state: &str, timeout: Duration) -> Result<String> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                bail!("timed out waiting for OAuth callback");
            }
            let Ok(Ok((mut stream, _))) = tokio::time::timeout(remaining, self.listener.accept()).await else {
                bail!("timed out waiting for OAuth callback");
            };
            let mut buf = vec![0u8; 16 * 1024];
            let mut read = 0usize;
            loop {
                match tokio::time::timeout(remaining, stream.read(&mut buf[read..])).await {
                    Ok(Ok(0)) => break,
                    Ok(Ok(n)) => {
                        read += n;
                        if read >= buf.len() || buf[..read].windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    _ => break,
                }
            }
            let request = String::from_utf8_lossy(&buf[..read]);
            let first = request.lines().next().unwrap_or("");
            let mut parts = first.split_whitespace();
            let target = parts.nth(1).unwrap_or("");
            let (path, query) = match target.split_once('?') {
                Some((p, q)) => (p, q),
                None => (target, ""),
            };
            if path != "/callback" {
                let _ =
                    stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                continue;
            }
            let params = parse_query(query);
            let get = |k: &str| params.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
            if let Some(err) = get("error") {
                let desc = get("error_description").unwrap_or_default();
                send_page(
                    &mut stream,
                    "400 Bad Request",
                    &format!("<html><body>Authorization failed: {err} {desc}</body></html>"),
                )
                .await;
                bail!("OAuth authorization failed: {err} {desc}");
            }
            if get("state").as_deref() != Some(expected_state) {
                send_page(&mut stream, "400 Bad Request", "<html><body>State mismatch.</body></html>").await;
                bail!("OAuth callback state mismatch");
            }
            match get("code").filter(|c| !c.is_empty()) {
                Some(code) => {
                    send_page(
                        &mut stream,
                        "200 OK",
                        "<html><body>Authentication complete. You may close this tab.</body></html>",
                    )
                    .await;
                    return Ok(code);
                }
                None => {
                    send_page(&mut stream, "400 Bad Request", "<html><body>Missing code.</body></html>").await;
                    bail!("OAuth callback had no code");
                }
            }
        }
    }
}

async fn post_token(client: &reqwest::Client, token_endpoint: &str, pairs: &[(&str, &str)]) -> Result<TokenResponse> {
    let res = client
        .post(token_endpoint)
        .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(form_encode(pairs))
        .send()
        .await
        .with_context(|| format!("calling OAuth token endpoint {token_endpoint}"))?;
    ensure_success(res.status(), token_endpoint)?;
    res.json::<TokenResponse>().await.with_context(|| format!("reading OAuth token response from {token_endpoint}"))
}

fn ensure_success(status: reqwest::StatusCode, endpoint: &str) -> Result<()> {
    if status.is_success() {
        Ok(())
    } else {
        bail!("OAuth token request to {endpoint} failed with {status}");
    }
}

async fn send_page(stream: &mut tokio::net::TcpStream, status: &str, body: &str) {
    let _ = stream
        .write_all(
            format!("HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes(),
        )
        .await;
    let _ = stream.flush().await;
}

/// Exchange an authorization code (with PKCE verifier) for tokens.
pub async fn exchange_code(
    client: &reqwest::Client,
    token_endpoint: &str,
    client_id: &str,
    code: &str,
    redirect_uri: &str,
    verifier: &str,
    resource: &str,
) -> Result<TokenResponse> {
    post_token(
        client,
        token_endpoint,
        &[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect_uri),
            ("client_id", client_id),
            ("code_verifier", verifier),
            ("resource", resource),
        ],
    )
    .await
}

/// Exchange a refresh token for a fresh access token.
pub async fn exchange_refresh(
    client: &reqwest::Client,
    token_endpoint: &str,
    client_id: Option<&str>,
    refresh_token: &str,
    resource: &str,
) -> Result<TokenResponse> {
    let mut pairs: Vec<(&str, &str)> = vec![("grant_type", "refresh_token"), ("refresh_token", refresh_token)];
    if let Some(id) = client_id.filter(|s| !s.is_empty()) {
        pairs.push(("client_id", id));
    }
    pairs.push(("resource", resource));
    post_token(client, token_endpoint, &pairs).await
}
