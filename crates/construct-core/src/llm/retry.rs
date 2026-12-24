//! Retry policy for the streaming client: which statuses retry, how long to
//! wait (honouring `Retry-After` in its three forms), jittered exponential
//! backoff, and endpoint URLs that keep a query string (Azure's
//! `?api-version=...`) intact. Pure helpers, so every rule is unit-tested
//! without a socket.

use super::notes::{self, Notes};
use std::time::{SystemTime, UNIX_EPOCH};

/// Retry a stream that failed before any output, once. True when retried.
pub(super) async fn stream_retry(stream_retries: &mut u32, notes: &mut dyn Notes) -> bool {
    if *stream_retries >= 1 {
        return false;
    }
    *stream_retries += 1;
    notes.record(notes::RETRY, "mid-stream error before output");
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    true
}

pub(super) const MAX_RETRY_WAIT_MS: u64 = 30_000;

/// Join `path` onto `base`, keeping a query string on `base` after the path.
pub(super) fn endpoint_url(base: &str, path: &str) -> String {
    let (prefix, query) = match base.split_once('?') {
        Some((p, q)) => (p.trim_end_matches('/'), Some(q)),
        None => (base.trim_end_matches('/'), None),
    };
    let path = path.trim_start_matches('/');
    match query {
        Some(q) => format!("{prefix}/{path}?{q}"),
        None => format!("{prefix}/{path}"),
    }
}

/// Billing exhaustion, or a hub's budget for this peer spent (#418), cannot
/// recover after a rate-limit backoff. Match the structured error fields
/// only; prose and unknown bodies keep normal retries.
fn spent(body: &str) -> bool {
    let hit = |c: &str| c == "insufficient_quota" || c == crate::budget::SPENT_CODE;
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else { return false };
    ["/error/code", "/error/type"].iter().any(|p| v.pointer(p).and_then(serde_json::Value::as_str).is_some_and(hit))
}

pub(super) fn retryable_status(status: u16, body: &str) -> bool {
    matches!(status, 408 | 409) || (status == 429 && !spent(body)) || (500..=599).contains(&status)
}

pub(super) fn parse_retry_after_ms(headers: &reqwest::header::HeaderMap, now: SystemTime) -> Option<u64> {
    if let Some(v) = headers.get("retry-after-ms").and_then(|v| v.to_str().ok()) {
        let t = v.trim();
        if let Ok(ms) = t.parse::<u64>() {
            return Some(ms.min(MAX_RETRY_WAIT_MS));
        }
        if let Ok(f) = t.parse::<f64>()
            && f.is_finite()
            && f >= 0.0
        {
            return Some((f.ceil() as u64).min(MAX_RETRY_WAIT_MS));
        }
        return None;
    }
    let v = headers.get("retry-after")?.to_str().ok()?.trim();
    if let Ok(secs) = v.parse::<u64>() {
        return Some(secs.saturating_mul(1000).min(MAX_RETRY_WAIT_MS));
    }
    parse_imf_fixdate(v).map(|epoch| {
        let now_secs = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        (epoch.saturating_sub(now_secs).max(0) as u64).saturating_mul(1000).min(MAX_RETRY_WAIT_MS)
    })
}

/// Parse an IMF-fixdate (`Wed, 21 Oct 2015 07:28:00 GMT`) to Unix seconds.
fn parse_imf_fixdate(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 29
        || !b.ends_with(b" GMT")
        || b.get(3) != Some(&b',')
        || b.get(7) != Some(&b' ')
        || b.get(11) != Some(&b' ')
        || b.get(16) != Some(&b' ')
        || b.get(19) != Some(&b':')
        || b.get(22) != Some(&b':')
    {
        return None;
    }
    let num = |a: usize, n: usize| -> Option<i64> {
        let mut v: i64 = 0;
        for &c in b.get(a..a + n)? {
            v = v * 10 + i64::from(c.checked_sub(b'0')?);
        }
        Some(v)
    };
    let month = match s.get(8..11)? {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let (day, year, hh, mm, ss) = (num(5, 2)?, num(12, 4)?, num(17, 2)?, num(20, 2)?, num(23, 2)?);
    if !(1..=31).contains(&day) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    // Civil date to days since 1970-01-01 (Howard Hinnant's formula).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp: i64 = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468).map(|days| days * 86_400 + hh * 3_600 + mm * 60 + ss)
}

pub(super) fn backoff_ms(attempt: u32, retry_after_ms: Option<u64>, seed: u64) -> u64 {
    if let Some(ms) = retry_after_ms {
        return ms.min(MAX_RETRY_WAIT_MS);
    }
    let base = 500u64.saturating_mul(1u64 << attempt.min(6)).min(MAX_RETRY_WAIT_MS);
    // ±25% deterministic jitter from `seed`: no RNG crate needed.
    let span = base / 2;
    let offset = seed % (span + 1);
    (base - base / 4 + offset).min(MAX_RETRY_WAIT_MS)
}

pub(super) fn jitter_seed() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| u64::from(d.subsec_nanos()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(HeaderName::from_bytes(k.as_bytes()).unwrap(), HeaderValue::from_str(v).unwrap());
        }
        h
    }

    #[test]
    fn endpoint_url_joins_and_preserves_query() {
        assert_eq!(
            endpoint_url("https://api.openai.com/v1", "chat/completions"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            endpoint_url("https://api.openai.com/v1/", "chat/completions"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            endpoint_url(
                "https://my.openai.azure.com/openai/deployments/gpt-5?api-version=2025-01-01",
                "chat/completions"
            ),
            "https://my.openai.azure.com/openai/deployments/gpt-5/chat/completions?api-version=2025-01-01"
        );
        assert_eq!(
            endpoint_url("https://my.openai.azure.com/openai/?api-version=2025-01-01", "models"),
            "https://my.openai.azure.com/openai/models?api-version=2025-01-01"
        );
    }

    #[test]
    fn retryable_statuses() {
        for s in [408, 409, 429, 500, 503] {
            assert!(retryable_status(s, "{}"), "{s}");
        }
        assert!(!retryable_status(429, r#"{"error":{"code":"insufficient_quota"}}"#));
        for s in [400, 401, 403, 404] {
            assert!(!retryable_status(s, "{}"), "{s}");
        }
    }

    #[test]
    fn retry_after_ms_takes_precedence_and_seconds_clamp() {
        let now = UNIX_EPOCH;
        assert_eq!(parse_retry_after_ms(&headers(&[("retry-after-ms", "750"), ("retry-after", "9")]), now), Some(750));
        assert_eq!(parse_retry_after_ms(&headers(&[("retry-after", "3")]), now), Some(3000));
        assert_eq!(parse_retry_after_ms(&headers(&[("retry-after", "120")]), now), Some(MAX_RETRY_WAIT_MS));
        assert_eq!(parse_retry_after_ms(&headers(&[("retry-after", "bogus")]), now), None);
        assert_eq!(parse_retry_after_ms(&HeaderMap::new(), now), None);
    }

    #[test]
    fn retry_after_http_date() {
        // 2015-10-21T07:28:00Z = 1445412480
        let now = UNIX_EPOCH + std::time::Duration::from_secs(1_445_412_480);
        assert_eq!(
            parse_retry_after_ms(&headers(&[("retry-after", "Wed, 21 Oct 2015 07:28:10 GMT")]), now),
            Some(10_000)
        );
        assert_eq!(parse_retry_after_ms(&headers(&[("retry-after", "Wed, 21 Oct 2015 07:27:00 GMT")]), now), Some(0));
    }

    #[test]
    fn backoff_honours_server_delay_and_jitters_exponential() {
        assert_eq!(backoff_ms(1, Some(1500), 0), 1500);
        assert_eq!(backoff_ms(1, Some(1500), 999), 1500);
        let vals: Vec<u64> = (0..64u64).map(|s| backoff_ms(1, None, s)).collect();
        assert!(vals.iter().all(|&v| (750..=1250).contains(&v)), "{vals:?}");
        assert!(vals.iter().collect::<std::collections::HashSet<_>>().len() > 1);
    }
}
