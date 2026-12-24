//! Pure parsers for the host specs in `sysinfo`: OS-release, memory, DMI, and GPU output.

#[cfg(any(test, target_os = "linux"))]
fn strip_quotes(v: &str) -> &str {
    let v = v.trim();
    let b = v.as_bytes();
    if b.len() >= 2 && ((b[0] == b'"' && b[b.len() - 1] == b'"') || (b[0] == b'\'' && b[b.len() - 1] == b'\'')) {
        v.get(1..v.len() - 1).unwrap_or(v)
    } else {
        v
    }
}

#[cfg(any(test, target_os = "linux"))]
fn os_release_values(content: &str) -> Vec<(String, String)> {
    content
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let (k, v) = line.split_once('=')?;
            Some((k.trim().to_string(), strip_quotes(v).to_string()))
        })
        .collect()
}

#[cfg(any(test, target_os = "linux"))]
pub(super) fn parse_os_release(content: &str) -> Option<String> {
    let values = os_release_values(content);
    let get =
        |key: &str| values.iter().find(|(k, _)| k == key).map(|(_, v)| v.trim().to_string()).filter(|v| !v.is_empty());
    let mut name = get("PRETTY_NAME").or_else(|| get("NAME"))?;
    if let Some(v) = get("VERSION_ID")
        && !name.to_ascii_lowercase().contains(&v.to_ascii_lowercase())
    {
        name.push(' ');
        name.push_str(&v);
    }
    Some(name)
}

#[cfg(any(test, target_os = "linux"))]
pub(super) fn parse_meminfo(content: &str) -> Option<u64> {
    content
        .lines()
        .find(|l| l.starts_with("MemTotal:"))?
        .split_whitespace()
        .nth(1)?
        .parse::<u64>()
        .ok()
        .map(|kb| kb.saturating_mul(1024))
}

#[cfg(any(test, target_os = "linux"))]
const PLACEHOLDERS: &[&str] = &[
    "system product name",
    "to be filled by o.e.m.",
    "default string",
    "not specified",
    "none",
    "unknown",
    "standard pc",
    "o.e.m.",
    "system manufacturer",
];

#[cfg(any(test, target_os = "linux"))]
fn clean(value: Option<&str>) -> Option<String> {
    let v = value?.trim();
    if v.is_empty() || PLACEHOLDERS.contains(&v.to_ascii_lowercase().as_str()) { None } else { Some(v.to_string()) }
}

#[cfg(any(test, target_os = "linux"))]
pub(super) fn combine_dmi(
    sys_vendor: Option<&str>,
    product_name: Option<&str>,
    board_vendor: Option<&str>,
    board_name: Option<&str>,
) -> Option<String> {
    let product = clean(product_name);
    let board = clean(board_name);
    let (vendor, model) = match (product, board) {
        (Some(p), _) => (clean(sys_vendor).or_else(|| clean(board_vendor)), Some(p)),
        (None, Some(b)) => (clean(board_vendor).or_else(|| clean(sys_vendor)), Some(b)),
        (None, None) => (clean(sys_vendor).or_else(|| clean(board_vendor)), None),
    };
    match (vendor, model) {
        (Some(v), Some(m)) => {
            Some(if m.to_ascii_lowercase().starts_with(&v.to_ascii_lowercase()) { m } else { format!("{v} {m}") })
        }
        (Some(v), None) => Some(v),
        (None, Some(m)) => Some(m),
        (None, None) => None,
    }
}

#[cfg(any(test, target_os = "linux", target_os = "macos"))]
fn push_unique(out: &mut Vec<String>, value: String) {
    if !value.is_empty() && !out.iter().any(|x| x == &value) {
        out.push(value);
    }
}

#[cfg(any(test, target_os = "linux"))]
pub(super) fn parse_nvidia_smi(output: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (name, mem) = match line.split_once(", ") {
            Some((n, m)) => (n.trim(), Some(m.trim())),
            None => (line, None),
        };
        let formatted =
            match mem.and_then(|m| m.strip_suffix("MiB")).and_then(|m| m.trim().parse::<u64>().ok()).filter(|m| *m > 0)
            {
                Some(mib) => {
                    if mib >= 1024 {
                        format!("{name} ({} GiB)", (mib + 512) / 1024)
                    } else {
                        format!("{name} ({mib} MiB)")
                    }
                }
                None => name.to_string(),
            };
        if !name.is_empty() {
            push_unique(&mut out, formatted);
        }
    }
    out
}

#[cfg(any(test, target_os = "linux"))]
pub(super) fn parse_lspci(output: &str) -> Vec<String> {
    const MARKERS: &[&str] = &["VGA compatible controller: ", "3D controller: ", "Display controller: "];
    let mut out = Vec::new();
    for line in output.lines() {
        for marker in MARKERS {
            if let Some(rest) = line.split_once(marker).map(|(_, r)| r) {
                let rest = match rest.rfind(" (rev ") {
                    Some(idx) if rest.get(idx..).is_some_and(|s| s.ends_with(')')) => rest.get(..idx).unwrap_or(rest),
                    _ => rest,
                };
                push_unique(&mut out, rest.trim().to_string());
                break;
            }
        }
    }
    out
}

#[cfg(any(test, target_os = "macos"))]
pub(super) fn parse_macos_displays(output: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in output.lines() {
        if let Some(v) = line.trim().strip_prefix("Chipset Model:") {
            push_unique(&mut out, v.trim().to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sysinfo::Specs;

    #[test]
    fn os_release_prefers_pretty_and_appends_version_id() {
        assert_eq!(parse_os_release("PRETTY_NAME=\"Omarchy\"\nVERSION_ID=\"4.6.1\"\n"), Some("Omarchy 4.6.1".into()));
        assert_eq!(
            parse_os_release("PRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\nVERSION_ID=\"24.04\"\n"),
            Some("Ubuntu 24.04.1 LTS".into())
        );
        assert_eq!(parse_os_release("NAME=\"Alpine Linux\"\nVERSION_ID=\"3.20\"\n"), Some("Alpine Linux 3.20".into()));
    }

    #[test]
    fn meminfo_parses_total_kib() {
        assert_eq!(parse_meminfo("MemTotal:       131693512 kB\nMemFree: 8000 kB\n"), Some(131_693_512 * 1024));
        let s = Specs { memory_bytes: Some(524_288 * 1024), ..Default::default() };
        assert_eq!(s.hardware_line().as_deref(), Some("512 MiB RAM"));
    }

    #[test]
    fn dmi_falls_back_past_placeholders() {
        assert_eq!(
            combine_dmi(
                Some("ASUS"),
                Some("System Product Name"),
                Some("ASUSTeK COMPUTER INC."),
                Some("PRIME Z790-A WIFI")
            ),
            Some("ASUSTeK COMPUTER INC. PRIME Z790-A WIFI".into())
        );
        assert_eq!(
            combine_dmi(Some("LENOVO"), Some("ThinkPad X1 Carbon"), None, None),
            Some("LENOVO ThinkPad X1 Carbon".into())
        );
        assert_eq!(combine_dmi(Some("Apple"), Some("Apple MacBook Pro"), None, None), Some("Apple MacBook Pro".into()));
        assert_eq!(combine_dmi(Some("None"), Some(""), None, Some("unknown")), None);
    }

    #[test]
    fn gpu_parsers() {
        assert_eq!(parse_nvidia_smi("NVIDIA GeForce RTX 4090, 24564 MiB\n"), vec!["NVIDIA GeForce RTX 4090 (24 GiB)"]);
        assert_eq!(
            parse_lspci(
                "00:02.0 Host bridge: Intel\n01:00.0 VGA compatible controller: NVIDIA Corporation AD102 [GeForce RTX 4090] (rev a1)\n"
            ),
            vec!["NVIDIA Corporation AD102 [GeForce RTX 4090]"]
        );
        assert_eq!(
            parse_macos_displays(
                "Graphics/Displays:\n\n    Apple M4 Max:\n\n      Chipset Model: Apple M4 Max\n      Type: GPU\n"
            ),
            vec!["Apple M4 Max"]
        );
    }
}
