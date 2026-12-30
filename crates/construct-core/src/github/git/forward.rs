//! Route parsing and upstream HTTP forwarding for the loopback Git proxy (#496).
//!
//! The design choice: only the four Git Smart-HTTP endpoints are routed; every
//! other path is refused with 403 so the loopback port can never act as a
//! general GitHub web or API proxy.

use super::http1::{self, HttpRequest};
use super::pkt;
use super::{ProxyCtx, UPSTREAM_ENV};
use crate::github::{classify, redact};
use crate::lock::MutexRecover;
use tokio::net::TcpStream;

pub(super) enum Endpoint {
    InfoUpload,
    Upload,
    InfoReceive,
    Receive,
}

pub(super) fn parse_route(nonce: &str, method: &str, target: &str) -> Option<(String, Endpoint, String)> {
    let prefix = format!("/p/{nonce}/");
    let rest = target.strip_prefix(&prefix)?;
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let mut segs = path.splitn(3, '/');
    let owner = segs.next()?;
    let raw_repo = segs.next()?;
    let suffix = segs.next()?;
    let repo_name = raw_repo.strip_suffix(".git").unwrap_or(raw_repo);
    let repo = classify::normalize_repo(&format!("{owner}/{repo_name}"))?;
    let (endpoint, upstream_suffix) = match (method, suffix, query) {
        ("GET", "info/refs", q) if q.contains("service=git-upload-pack") => {
            (Endpoint::InfoUpload, format!("info/refs?{q}"))
        }
        ("POST", "git-upload-pack", "") => (Endpoint::Upload, "git-upload-pack".into()),
        ("GET", "info/refs", q) if q.contains("service=git-receive-pack") => {
            (Endpoint::InfoReceive, format!("info/refs?{q}"))
        }
        ("POST", "git-receive-pack", "") => (Endpoint::Receive, "git-receive-pack".into()),
        _ => return None,
    };
    Some((repo, endpoint, upstream_suffix))
}

pub(super) fn upstream_base() -> String {
    std::env::var(UPSTREAM_ENV)
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "https://github.com".into())
}

pub(super) async fn forward(
    stream: &mut TcpStream,
    ctx: &ProxyCtx,
    repo: &str,
    req: &HttpRequest,
    upstream_suffix: &str,
    require_token: bool,
    record_advertised: bool,
) {
    let token = match ctx.session.resolve_token(&ctx.policy) {
        Ok(t) => Some(t),
        Err(e) if require_token => {
            http1::write_text_error(stream, 401, &e).await;
            return;
        }
        Err(_) => None,
    };
    let url = format!("{}/{repo}.git/{upstream_suffix}", ctx.upstream.trim_end_matches('/'));
    let method = if req.method == "POST" { reqwest::Method::POST } else { reqwest::Method::GET };
    let mut out_req = ctx.http.request(method, &url);
    if let Some(tok) = &token {
        let cred = crate::base64::encode(format!("x-access-token:{tok}").as_bytes());
        out_req = out_req.header("authorization", format!("Basic {cred}"));
    }
    for name in ["content-type", "content-encoding", "git-protocol", "accept"] {
        if let Some(val) = req.header(name) {
            out_req = out_req.header(name, val);
        }
    }
    if !req.body.is_empty() {
        out_req = out_req.body(req.body.clone());
    }
    let mut cancel = ctx.cancel.clone();
    let resp = tokio::select! {
        r = out_req.send() => Some(r),
        Ok(_) = cancel.wait_for(|c| *c) => None,
    };
    let Some(resp) = resp else {
        http1::write_text_error(stream, 403, "construct git proxy: cancelled").await;
        return;
    };
    let resp = match resp {
        Ok(r) => r,
        Err(e) => {
            let msg =
                redact(format!("construct git proxy: upstream error: {e}").as_bytes(), token.as_deref().unwrap_or(""));
            http1::write_text_error(stream, 502, &String::from_utf8_lossy(&msg)).await;
            return;
        }
    };
    let status = resp.status().as_u16();
    let content_type = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_string();
    let bytes = match resp.bytes().await {
        Ok(b) => b.to_vec(),
        Err(e) => {
            http1::write_text_error(stream, 502, &format!("construct git proxy: read upstream: {e}")).await;
            return;
        }
    };
    if record_advertised && status == 200 {
        let parsed = pkt::parse_info_refs(&bytes);
        ctx.advertised.lock_recover().insert(repo.to_ascii_lowercase(), parsed);
    }
    let body = if status != 200 && token.is_none() && matches!(status, 401 | 403) {
        b"construct git proxy: authentication required; run `gh auth login` or set [github] token in config.toml\n"
            .to_vec()
    } else if status != 200 {
        redact(&bytes, token.as_deref().unwrap_or(""))
    } else {
        bytes
    };
    let _ = http1::write_response(stream, status, &content_type, &[("Cache-Control", "no-cache")], &body).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_only_git_smart_http_endpoints() {
        assert!(parse_route("abc", "GET", "/p/abc/o/r.git/info/refs?service=git-upload-pack").is_some());
        assert!(parse_route("abc", "POST", "/p/abc/o/r.git/git-upload-pack").is_some());
        assert!(parse_route("abc", "GET", "/p/abc/o/r.git/info/refs?service=git-receive-pack").is_some());
        assert!(parse_route("abc", "POST", "/p/abc/o/r.git/git-receive-pack").is_some());
        assert!(parse_route("wrong", "GET", "/p/abc/o/r.git/info/refs?service=git-upload-pack").is_none());
        assert!(parse_route("abc", "GET", "/p/abc/o/r/issues").is_none());
        assert!(parse_route("abc", "GET", "/p/abc/o/r.git/HEAD").is_none());
    }
}
