//! `[sandbox]`: the tool boundary's settings, and `memory_max` read as bytes.
//!
//! `fallback` says what happens on a machine with no sandbox to enforce
//! `mode` (a kernel without Landlock): ask, run without one, or refuse
//! (ADR 0087). Whether the machine has one is `probe.rs`'s to say.
//!
//! `memory_max` is a share of this machine's RAM by default, never a fixed
//! number: one fixed size is wrong on either an 8 GB laptop or a 128 GB
//! workstation (#230, ADR 0061). The sandbox helper enforces it.

use serde::{Deserialize, Serialize};

mod probe;
pub use probe::{PROBE_ENV, missing, warning};

/// What `memory_max` is when the config doesn't say.
pub const MEMORY_MAX_DEFAULT: &str = "50%";

fn default_network() -> String {
    "on".into()
}

fn is_network_on(v: &str) -> bool {
    v.eq_ignore_ascii_case("on") || v.is_empty()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SandboxConfig {
    /// "workspace" (default): tools read and write the working directory and
    /// read system paths and toolchains, nothing else under $HOME.
    /// "read-only": no writes outside construct's temp dir. "off": no boundary.
    pub mode: String,
    /// Extra paths tools may read (`~/` expands).
    pub allow_read: Vec<String>,
    /// Extra paths tools may read and write.
    pub allow_write: Vec<String>,
    /// Extra glob patterns denied to file tools even inside allowed roots
    /// (layered over the built-in secret-file deny list; prefix `!` to
    /// exempt). Only read from `$CONSTRUCT_HOME/config.toml` (#450).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny_read: Vec<String>,
    /// Variables shell commands get although they look like credentials, by
    /// exact name (`["NPM_TOKEN"]`). A command can send one anywhere it can
    /// connect; the model still sees the value redacted (ADR 0105).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow_env: Vec<String>,
    /// "on" (default): shell calls keep network access (#451).
    /// "off": opt-in network block wired to `Policy.no_network`.
    #[serde(default = "default_network", skip_serializing_if = "is_network_on")]
    pub network: String,
    /// The most memory one shell call's process tree (or one MCP server's)
    /// may hold before it is killed: a share of RAM (`"50%"`), a size
    /// (`"8G"`, `"512M"`, bytes), or `"off"`. Applies with any `mode`. A share
    /// is lowered to 75% of the memory free when the call starts, never below
    /// 1 GiB; a size is taken as written.
    pub memory_max: String,
    /// What shell commands do when this machine can't sandbox them (ADR 0087).
    pub fallback: Fallback,
}

/// `[sandbox] fallback`: what to do when `mode` asks for a boundary this
/// machine can't enforce.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fallback {
    /// Ask the user before the first shell command; nobody to ask is a no.
    #[default]
    Ask,
    /// Run everything without a sandbox, as `mode = "off"` does, and say so.
    Off,
    /// Never run a shell command; the file tools keep their path checks.
    Refuse,
}

impl Fallback {
    /// The value as `config.toml` spells it.
    pub fn word(self) -> &'static str {
        match self {
            Fallback::Ask => "ask",
            Fallback::Off => "off",
            Fallback::Refuse => "refuse",
        }
    }
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            mode: "workspace".into(),
            allow_read: vec![],
            allow_write: vec![],
            deny_read: vec![],
            allow_env: vec![],
            network: default_network(),
            memory_max: MEMORY_MAX_DEFAULT.into(),
            fallback: Fallback::default(),
        }
    }
}

impl SandboxConfig {
    /// `memory_max` in bytes, `None` when off (or when RAM can't be read for
    /// a share), or why the setting doesn't parse.
    pub fn memory_max_bytes(&self) -> Result<Option<u64>, String> {
        parse_memory(&self.memory_max, physical_memory())
    }

    /// Whether `memory_max` is a share of RAM rather than a size.
    pub fn memory_max_is_share(&self) -> bool {
        self.memory_max.trim().ends_with('%')
    }

    /// Check that every `[sandbox] deny_read` glob parses cleanly.
    pub fn validate_deny_read(&self) -> Result<(), String> {
        for raw in &self.deny_read {
            let rule = raw.trim();
            let pat = rule.strip_prefix('!').unwrap_or(rule).trim();
            if pat.is_empty() {
                continue;
            }
            globset::GlobBuilder::new(pat)
                .case_insensitive(true)
                .build()
                .map_err(|e| format!("[sandbox] deny_read pattern {raw:?}: {e}"))?;
        }
        Ok(())
    }

    /// Check that every `[sandbox] allow_env` entry is a name that can pass.
    pub fn validate_allow_env(&self) -> Result<(), String> {
        for name in &self.allow_env {
            if never_passed(name) {
                return Err(format!(
                    "[sandbox] allow_env can't name {name}: it lets a command act as the user elsewhere, so tools never get it"
                ));
            }
            if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return Err(format!("[sandbox] allow_env entry {name:?}: expected one variable's exact name"));
            }
        }
        Ok(())
    }

    /// Check that `[sandbox] network` is `"on"` or `"off"`.
    pub fn validate_network(&self) -> Result<(), String> {
        match self.network.trim().to_ascii_lowercase().as_str() {
            "on" | "off" | "" => Ok(()),
            other => Err(format!("[sandbox] network = {other:?}: expected \"on\" or \"off\"")),
        }
    }

    /// The fallback in force on a machine that does (`has_sandbox`) or
    /// doesn't have a sandbox: `None` when there is nothing to fall back
    /// from, because the machine has one or `mode` is already `"off"`.
    pub fn fallback_for(&self, has_sandbox: bool) -> Option<Fallback> {
        (!has_sandbox && self.mode != "off").then_some(self.fallback)
    }

    /// The fallback this process runs under: `None` when this machine
    /// enforces `mode`, or `mode` is `"off"` anyway.
    pub fn fallback_in_force(&self) -> Option<Fallback> {
        self.fallback_for(missing().is_none())
    }

    /// Whether shell commands run without network access (`[sandbox] network = "off"`).
    pub fn no_network(&self) -> bool {
        self.network.trim().eq_ignore_ascii_case("off")
    }
}

/// Variables no setting passes to a tool: with the user's ssh-agent a command
/// can push anywhere the user can, and with Deck's control gateway it could
/// steer tasks outside the `deck` tool.
pub fn never_passed(name: &str) -> bool {
    name == "SSH_AUTH_SOCK" || super::deck::CONTROL_ENV.contains(&name)
}

/// `setting` in bytes against `ram` bytes of RAM.
fn parse_memory(setting: &str, ram: Option<u64>) -> Result<Option<u64>, String> {
    let s = setting.trim().to_ascii_lowercase();
    let bad = || {
        format!(
            "[sandbox] memory_max = {setting:?}: expected a share of RAM (\"50%\"), a size (\"8G\", \"512M\") or \"off\""
        )
    };
    if s == "off" || s.is_empty() {
        return Ok(None);
    }
    if let Some(pct) = s.strip_suffix('%') {
        let pct: f64 = pct.trim().parse().map_err(|_| bad())?;
        if !pct.is_finite() || pct <= 0.0 || pct > 100.0 {
            return Err(bad());
        }
        return Ok(ram.map(|r| (r as f64 * pct / 100.0) as u64));
    }
    let s = s.strip_suffix('b').unwrap_or(&s);
    let s = s.strip_suffix('i').unwrap_or(s);
    let (num, shift) = match s.char_indices().last() {
        Some((i, 'k')) => (s.get(..i), 10),
        Some((i, 'm')) => (s.get(..i), 20),
        Some((i, 'g')) => (s.get(..i), 30),
        Some((i, 't')) => (s.get(..i), 40),
        _ => (Some(s), 0),
    };
    let n: f64 = num.unwrap_or_default().trim().parse().map_err(|_| bad())?;
    if !n.is_finite() || n <= 0.0 {
        return Err(bad());
    }
    Ok(Some((n * (1u64 << shift) as f64) as u64))
}

/// Installed RAM in bytes.
pub(crate) fn physical_memory() -> Option<u64> {
    // SAFETY: sysconf only reads system constants.
    let (pages, size) = unsafe { (libc::sysconf(libc::_SC_PHYS_PAGES), libc::sysconf(libc::_SC_PAGESIZE)) };
    (pages > 0 && size > 0).then(|| pages as u64 * size as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_max_reads_shares_sizes_and_off() {
        let ram = Some(16 << 30);
        assert_eq!(parse_memory("50%", ram), Ok(Some(8 << 30)));
        assert_eq!(parse_memory("8G", ram), Ok(Some(8 << 30)));
        assert_eq!(parse_memory("512MiB", ram), Ok(Some(512 << 20)));
        assert_eq!(parse_memory("1.5g", ram), Ok(Some(3 << 29)));
        assert_eq!(parse_memory("4096", ram), Ok(Some(4096)));
        assert_eq!(parse_memory("off", ram), Ok(None));
        assert_eq!(parse_memory("50%", None), Ok(None));
        for bad in ["lots", "0%", "150%", "-1G", "0", "infG", "nan%"] {
            assert!(parse_memory(bad, ram).is_err(), "{bad}");
        }
    }

    #[test]
    fn fallback_applies_only_without_a_sandbox_and_with_a_boundary_asked_for() {
        let mut cfg = SandboxConfig::default();
        assert_eq!(cfg.fallback_for(true), None);
        assert_eq!(cfg.fallback_for(false), Some(Fallback::Ask));
        cfg.fallback = Fallback::Off;
        assert_eq!(cfg.fallback_for(false), Some(Fallback::Off));
        cfg.mode = "off".into();
        assert_eq!(cfg.fallback_for(false), None, "off by choice needs no fallback");
        let parsed: SandboxConfig = toml::from_str("fallback = \"refuse\"").unwrap();
        assert_eq!(parsed.fallback, Fallback::Refuse);
        assert!(toml::from_str::<SandboxConfig>("fallback = \"maybe\"").is_err());
    }

    #[test]
    fn allow_env_takes_exact_names_and_no_handles() {
        let check = |n: &str| SandboxConfig { allow_env: vec![n.into()], ..Default::default() }.validate_allow_env();
        assert_eq!(check("NPM_TOKEN"), Ok(()));
        for bad in ["SSH_AUTH_SOCK", "DECK_CONTROL_TOKEN", "NPM_*", "$NPM_TOKEN", "A=b", ""] {
            assert!(check(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn this_machine_has_ram() {
        assert!(physical_memory().is_some_and(|b| b > 1 << 20));
    }
}
