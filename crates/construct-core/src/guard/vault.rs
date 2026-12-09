//! Exact-value session secret vault (#450).
//!
//! Loads non-empty, non-trivial secret values from workspace `.env*` files
//! (refreshed automatically when file or directory mtimes change) and resolved
//! `secretspec` values into an in-RAM Aho-Corasick matcher covering raw,
//! base64, and URL-encoded forms. Hits are replaced with `[REDACTED:<VAR>]`.

use super::dotenv;
use super::patterns::placeholder;
use aho_corasick::{AhoCorasick, AhoCorasickBuilder, MatchKind};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Directories skipped when scanning a workspace for `.env*` files.
const SKIP_DIRS: &[&str] = &[".git", "node_modules", "target", ".venv", "venv", "dist", "build", ".next"];

/// Maximum directory depth under `cwd` scanned for `.env*` files.
const SCAN_DEPTH: usize = 3;

/// Common non-secret env values skipped to keep false positives near zero.
const TRIVIAL_WORDS: &[&str] = &[
    "development",
    "production",
    "staging",
    "testing",
    "localhost",
    "127.0.0.1",
    "0.0.0.0",
    "disabled",
    "enabled",
    "undefined",
    "postgresql",
    "postgres",
    "sqlite3",
    "mongodb",
    "application/json",
    "text/plain",
    "text/html",
    "en_us.utf-8",
    "us-east-1",
    "us-east-2",
    "us-west-1",
    "us-west-2",
    "eu-west-1",
    "eu-central-1",
    "ap-southeast-1",
    "ap-northeast-1",
    "changeme",
    "replace_me",
    "your_api_key_here",
];

const DOTENV_EXEMPT: &[&str] = &[".env.example", ".env.sample", ".env.template", ".env.dist"];

type FileStamp = (PathBuf, Option<SystemTime>, u64);

pub(super) struct Vault {
    cwd: Option<PathBuf>,
    /// Extra `(VAR, value)` pairs injected directly (for tests).
    extra: Vec<(String, String)>,
    cwd_mtime: Option<SystemTime>,
    files: Vec<FileStamp>,
    resolved_snapshot: Vec<(String, String)>,
    matcher: Option<AhoCorasick>,
    replacements: Vec<String>,
}

impl Vault {
    pub(super) fn new(cwd: Option<PathBuf>, extra: Vec<(String, String)>) -> Self {
        let mut v = Self {
            cwd,
            extra,
            cwd_mtime: None,
            files: Vec::new(),
            resolved_snapshot: Vec::new(),
            matcher: None,
            replacements: Vec::new(),
        };
        v.rebuild();
        v
    }

    /// Refresh if `.env*` mtimes, `cwd` mtime, or resolved secrets changed,
    /// then scrub exact matches from `input`.
    pub(super) fn redact(&mut self, input: &str) -> (String, usize) {
        self.refresh_if_needed();
        let Some(ac) = &self.matcher else {
            return (input.to_string(), 0);
        };
        let mut out = String::with_capacity(input.len());
        let mut last = 0usize;
        let mut count = 0usize;
        for m in ac.find_iter(input) {
            out.push_str(input.get(last..m.start()).unwrap_or(""));
            if let Some(rep) = self.replacements.get(m.pattern().as_usize()) {
                out.push_str(rep);
            }
            last = m.end();
            count += 1;
        }
        if count == 0 {
            return (input.to_string(), 0);
        }
        out.push_str(input.get(last..).unwrap_or(""));
        (out, count)
    }

    fn refresh_if_needed(&mut self) {
        let mut dirty = false;
        if let Some(cwd) = &self.cwd {
            let now_cwd = std::fs::metadata(cwd).ok().and_then(|m| m.modified().ok());
            if now_cwd != self.cwd_mtime {
                dirty = true;
            }
            if !dirty {
                for (path, mtime, len) in &self.files {
                    let meta = std::fs::metadata(path).ok();
                    let cur_m = meta.as_ref().and_then(|m| m.modified().ok());
                    let cur_l = meta.as_ref().map_or(0, std::fs::Metadata::len);
                    if cur_m != *mtime || cur_l != *len {
                        dirty = true;
                        break;
                    }
                }
            }
        }
        if !dirty && crate::secrets::resolved() != self.resolved_snapshot {
            dirty = true;
        }
        if dirty {
            self.rebuild();
        }
    }

    fn rebuild(&mut self) {
        let mut pairs: Vec<(String, String)> = Vec::new();
        self.files.clear();
        if let Some(cwd) = &self.cwd {
            self.cwd_mtime = std::fs::metadata(cwd).ok().and_then(|m| m.modified().ok());
            let mut found = Vec::new();
            collect_dotenv_files(cwd, 0, &mut found);
            found.sort();
            for path in found {
                if let Ok(meta) = std::fs::metadata(&path) {
                    let mtime = meta.modified().ok();
                    let len = meta.len();
                    self.files.push((path.clone(), mtime, len));
                }
                if let Ok(text) = std::fs::read_to_string(&path) {
                    for entry in dotenv::parse(&text) {
                        pairs.push((entry.key, entry.value));
                    }
                }
            }
        }
        let resolved = crate::secrets::resolved();
        self.resolved_snapshot = resolved.clone();
        pairs.extend(resolved);
        pairs.extend(self.extra.iter().cloned());

        let mut patterns: Vec<String> = Vec::new();
        let mut replacements: Vec<String> = Vec::new();
        let mut seen: HashMap<String, usize> = HashMap::new();
        let mut add = |pat: String, var: &str| {
            if pat.len() < 8 || seen.contains_key(&pat) {
                return;
            }
            seen.insert(pat.clone(), patterns.len());
            patterns.push(pat);
            replacements.push(format!("[REDACTED:{var}]"));
        };

        for (var, val) in pairs {
            if is_trivial_value(&val) {
                continue;
            }
            add(val.clone(), &var);
            let b64 = base64_encode(val.as_bytes());
            add(b64.clone(), &var);
            let b64_nopad = b64.trim_end_matches('=').to_string();
            if b64_nopad != b64 {
                add(b64_nopad, &var);
            }
            let url_up = url_encode(&val, true);
            if url_up != val {
                add(url_up, &var);
            }
            let url_lo = url_encode(&val, false);
            if url_lo != val {
                add(url_lo, &var);
            }
        }

        if patterns.is_empty() {
            self.matcher = None;
            self.replacements.clear();
            return;
        }
        self.matcher = AhoCorasickBuilder::new().match_kind(MatchKind::LeftmostLongest).build(&patterns).ok();
        self.replacements = replacements;
    }
}

fn collect_dotenv_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        if ft.is_dir() {
            if depth < SCAN_DEPTH && !SKIP_DIRS.contains(&name) {
                collect_dotenv_files(&path, depth + 1, out);
            }
        } else if (ft.is_file() || ft.is_symlink()) && is_dotenv_secret_name(name) {
            out.push(path);
        }
    }
}

fn is_dotenv_secret_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    (lower == ".env" || lower.starts_with(".env.")) && !DOTENV_EXEMPT.contains(&lower.as_str())
}

/// Skip trivial/non-secret values so exact-value redaction keeps false
/// positives near zero (#450).
pub(super) fn is_trivial_value(val: &str) -> bool {
    let trimmed = val.trim();
    if trimmed.len() < 8 || placeholder(trimmed) {
        return true;
    }
    // Pure integers, decimals, ports, or version numbers.
    if trimmed.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'_' | b':')) {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if TRIVIAL_WORDS.contains(&lower.as_str()) {
        return true;
    }
    // Local credential-less URLs (`http://localhost:3000`, `http://127.0.0.1:8080`).
    if let Some((_, rest)) = lower.split_once("://")
        && !rest.contains('@')
        && (rest.starts_with("localhost") || rest.starts_with("127.0.0.1") || rest.starts_with("0.0.0.0"))
    {
        return true;
    }
    // Obvious filesystem paths without credentials.
    if trimmed.starts_with("./")
        || trimmed.starts_with("../")
        || ["/usr/", "/bin/", "/etc/", "/var/", "/tmp/", "/opt/", "/home/", "/Users/"]
            .iter()
            .any(|p| trimmed.starts_with(p))
    {
        return true;
    }
    false
}

/// Standard Base64 encoder (RFC 4648) with no extra crate dependency.
pub(super) fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Percent-encode non-unreserved bytes (RFC 3986).
pub(super) fn url_encode(input: &str, upper: bool) -> String {
    let hex: &[u8; 16] = if upper { b"0123456789ABCDEF" } else { b"0123456789abcdef" };
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(hex[(b >> 4) as usize] as char);
            out.push(hex[(b & 0x0f) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trivial_values_are_skipped_and_real_secrets_are_kept() {
        for skip in [
            "",
            "short",
            "12345678",
            "development",
            "PRODUCTION",
            "localhost",
            "http://localhost:3000",
            "http://127.0.0.1:8080/api",
            "<from secretspec>",
            "/usr/local/bin/tool",
            "./config.toml",
        ] {
            assert!(is_trivial_value(skip), "expected trivial: {skip}");
        }
        for keep in ["s3cr3t_token_value_99", "postgres://app:Hunter2pass@localhost:5432/db", "a+b/c=d&e?f#g"] {
            assert!(!is_trivial_value(keep), "expected non-trivial: {keep}");
        }
    }

    #[test]
    fn redacts_raw_base64_and_url_encoded_forms() {
        let secret = "my/secret+val=99";
        let mut v = Vault::new(None, vec![("STRIPE_KEY".into(), secret.into())]);
        let b64 = base64_encode(secret.as_bytes());
        let url = url_encode(secret, true);
        let text = format!("raw={secret} b64={b64} url={url}");
        let (out, count) = v.redact(&text);
        assert_eq!(count, 3);
        assert_eq!(out, "raw=[REDACTED:STRIPE_KEY] b64=[REDACTED:STRIPE_KEY] url=[REDACTED:STRIPE_KEY]");
    }
}
