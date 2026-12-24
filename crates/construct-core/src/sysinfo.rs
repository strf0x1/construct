//! Host specs for the system prompt: make/model, RAM, GPU, and a human-readable OS name/version.
//! Computed once per process via `LazyLock`, never fails (every field is optional and degrades
//! cleanly), and uses pure `std` with short bounded timeouts on any subprocess.

use std::process::{Child, Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Specs {
    /// Human-readable OS name and version, e.g. "Omarchy 4.6.1" or "macOS 15.2".
    pub os: Option<String>,
    /// Computer make and model, e.g. "ASUS PRIME Z790-A WIFI" or "Mac16,1 (Apple M4 Max)".
    pub machine: Option<String>,
    /// Total physical memory in bytes.
    pub memory_bytes: Option<u64>,
    /// Detected GPU descriptions (at most 2 shown in the prompt).
    pub gpus: Vec<String>,
}

impl Specs {
    pub fn os_line(&self) -> String {
        self.format_os_line(std::env::consts::OS, std::env::consts::ARCH)
    }

    fn format_os_line(&self, os: &str, arch: &str) -> String {
        match self.os.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(pretty) => format!("{} ({os} {arch})", crate::text::truncate(pretty, 60)),
            None => format!("{os} {arch}"),
        }
    }

    pub fn hardware_line(&self) -> Option<String> {
        let mut parts: Vec<String> = Vec::new();
        if let Some(m) = self.machine.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            parts.push(crate::text::truncate(m, 80));
        }
        if let Some(b) = self.memory_bytes.filter(|b| *b > 0) {
            parts.push(format_memory(b));
        }
        let mut seen: Vec<&str> = Vec::new();
        for g in &self.gpus {
            let g = g.trim();
            if !g.is_empty() && !seen.contains(&g) {
                seen.push(g);
            }
        }
        if !seen.is_empty() {
            parts.push(format!("GPU: {}", crate::text::truncate(&seen[..seen.len().min(2)].join(" + "), 100)));
        }
        if parts.is_empty() { None } else { Some(parts.join(", ")) }
    }
}

fn format_memory(b: u64) -> String {
    if b >= 1 << 30 {
        format!("{} GiB RAM", (b.saturating_add(1 << 29)) / (1 << 30))
    } else {
        format!("{} MiB RAM", ((b.saturating_add(1 << 19)) / (1 << 20)).max(1))
    }
}

pub fn cached() -> &'static Specs {
    static SPECS: LazyLock<Specs> = LazyLock::new(collect);
    &SPECS
}

fn collect() -> Specs {
    #[cfg(target_os = "linux")]
    {
        collect_linux()
    }
    #[cfg(target_os = "macos")]
    {
        collect_macos()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Specs::default()
    }
}

#[cfg(target_os = "linux")]
fn read(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn run_cmd(program: &str, args: &[&str], timeout: Duration) -> Option<String> {
    let mut child: Child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = String::new();
        let _ = stdout.by_ref().take(65_536).read_to_string(&mut buf);
        let _ = tx.send(buf);
    });
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return status.success().then(|| rx.recv_timeout(Duration::from_secs(1)).ok()).flatten();
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => return None,
        }
    }
}

#[cfg(target_os = "linux")]
fn collect_linux() -> Specs {
    let machine = {
        let get = |name: &str| read(&format!("/sys/devices/virtual/dmi/id/{name}"));
        combine_dmi(
            get("sys_vendor").as_deref(),
            get("product_name").as_deref(),
            get("board_vendor").as_deref(),
            get("board_name").as_deref(),
        )
        .or_else(|| {
            std::fs::read("/proc/device-tree/model")
                .ok()
                .map(|b| String::from_utf8_lossy(&b).trim_matches('\0').trim().to_string())
                .filter(|s| !s.is_empty())
        })
    };
    let mut gpus =
        run_cmd("nvidia-smi", &["--query-gpu=name,memory.total", "--format=csv,noheader"], Duration::from_millis(500))
            .map(|o| parse_nvidia_smi(&o))
            .unwrap_or_default();
    if gpus.is_empty() {
        gpus = run_cmd("lspci", &[], Duration::from_millis(500)).map(|o| parse_lspci(&o)).unwrap_or_default();
    }
    Specs {
        os: read("/etc/os-release").and_then(|c| parse_os_release(&c)),
        machine,
        memory_bytes: read("/proc/meminfo").and_then(|c| parse_meminfo(&c)),
        gpus,
    }
}

#[cfg(target_os = "macos")]
fn collect_macos() -> Specs {
    fn cmd(args: &[&str]) -> Option<String> {
        run_cmd("sysctl", args, Duration::from_millis(500)).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }
    fn sw(args: &[&str]) -> Option<String> {
        run_cmd("sw_vers", args, Duration::from_millis(500)).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }
    let os = match (sw(&["-productName"]), sw(&["-productVersion"])) {
        (Some(n), Some(v)) => Some(format!("{n} {v}")),
        (Some(n), _) => Some(n),
        (_, Some(v)) => Some(v),
        (None, None) => None,
    };
    let machine = match (cmd(&["-n", "hw.model"]), cmd(&["-n", "machdep.cpu.brand_string"])) {
        (Some(m), Some(c)) => Some(format!("{m} ({c})")),
        (Some(m), None) => Some(m),
        (None, Some(c)) => Some(c),
        (None, None) => None,
    };
    Specs {
        os,
        machine,
        memory_bytes: cmd(&["-n", "hw.memsize"]).and_then(|s| s.parse().ok()),
        gpus: run_cmd("system_profiler", &["SPDisplaysDataType"], Duration::from_millis(800))
            .map(|o| parse_macos_displays(&o))
            .unwrap_or_default(),
    }
}

mod parsers;
#[cfg(target_os = "macos")]
use parsers::parse_macos_displays;
#[cfg(target_os = "linux")]
use parsers::{combine_dmi, parse_lspci, parse_meminfo, parse_nvidia_smi, parse_os_release};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_format_full_and_empty_specs() {
        let full = Specs {
            os: Some("Omarchy 4.6.1".into()),
            machine: Some("ASUS PRIME Z790-A WIFI".into()),
            memory_bytes: Some(131_693_512 * 1024),
            gpus: vec!["NVIDIA GeForce RTX 4090 (24 GiB)".into()],
        };
        assert_eq!(full.format_os_line("linux", "x86_64"), "Omarchy 4.6.1 (linux x86_64)");
        assert_eq!(
            full.hardware_line().as_deref(),
            Some("ASUS PRIME Z790-A WIFI, 126 GiB RAM, GPU: NVIDIA GeForce RTX 4090 (24 GiB)")
        );
        let empty = Specs::default();
        assert_eq!(empty.format_os_line("linux", "x86_64"), "linux x86_64");
        assert_eq!(empty.hardware_line(), None);
    }
}
