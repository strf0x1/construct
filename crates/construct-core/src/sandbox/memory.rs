//! The memory ceiling on a tool's process tree (#230, ADR 0061): the helper's
//! watchdog and the line it leaves when it fires.
//!
//! The design choice: the supervising helper samples the real memory of the
//! whole tree it already owns and kills the tree past `[sandbox] memory_max`,
//! instead of a cgroup (needs systemd delegation, absent in CI, containers and
//! on macOS) or an rlimit (per process, and `RLIMIT_AS` counts address space,
//! not memory). Because the helper did the kill, the cause is definite and the
//! model is told so in prose. What a sample counts is per platform, in
//! `supervise.rs` (anonymous resident plus swapped) and `supervise_macos.rs`
//! (physical footprint, which includes compressed pages).
//!
//! A ceiling that is a share of RAM says nothing about who else is using it,
//! so the helper lowers it at the start of a call to a share of what is free
//! then (`Ceiling::at_start`, ADR 0112).

use std::time::Duration;

/// Prefix of the helper's stderr line when it killed the tree for memory:
/// `construct-memory <used bytes> <limit bytes> <prose>`.
pub const MEMORY: &str = "construct-memory";

/// How often the helper samples. A runaway grows about 1.5 GB/s (#230), so
/// the tree can pass the limit by a few hundred MB before it is killed.
pub const SAMPLE: Duration = Duration::from_millis(100);

/// The share of the free memory one tree may take, leaving the rest for the
/// programs that were there first.
const FREE_SHARE: f64 = 0.75;

/// A ceiling is never lowered below this: on a machine with nothing to spare,
/// `git status` still has to run.
const LOWEST: u64 = 1 << 30;

/// Says in the helper's line that the limit was lowered (and is how
/// `parse` knows).
const LOWERED: &str = "lowered because other programs are using most of this machine's memory";

/// What one tree may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ceiling {
    pub bytes: u64,
    /// It is under `[sandbox] memory_max`, for want of free memory.
    pub lowered: bool,
}

impl Ceiling {
    /// The ceiling for a tree started now: `max`, or less when it is a
    /// `share` of RAM and other programs hold much of that.
    pub fn at_start(max: u64, share: bool) -> Self {
        Self::among(max, if share { available() } else { None })
    }

    fn among(max: u64, free: Option<u64>) -> Self {
        let fits = free.map_or(max, |f| ((f as f64 * FREE_SHARE) as u64).max(LOWEST));
        Self { bytes: max.min(fits), lowered: fits < max }
    }
}

/// A tree the helper killed: what it held, and the ceiling it passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Killed {
    pub used: u64,
    pub ceiling: Ceiling,
}

/// Bytes programs can still take without the system running short, `None`
/// when it can't be read. Linux's own estimate counts the page cache it can
/// drop.
#[cfg(target_os = "linux")]
fn available() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb: u64 =
        info.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?.split_whitespace().next()?.parse().ok()?;
    Some(kb * 1024)
}

/// As on Linux, from the percentage of RAM macOS calls free (what
/// `memory_pressure` prints).
#[cfg(target_os = "macos")]
fn available() -> Option<u64> {
    let (mut level, mut size) = (0i32, size_of::<i32>());
    // SAFETY: the name is a C string and the buffer is as long as `size` says.
    let r = unsafe {
        libc::sysctlbyname(
            c"kern.memorystatus_level".as_ptr(),
            (&raw mut level).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    let level = u64::try_from(level).ok().filter(|l| r == 0 && (1..=100).contains(l))?;
    Some(crate::config::physical_memory()? / 100 * level)
}

/// The line the helper writes when it kills the tree. The trailing prose is
/// for readers that show the helper's stderr raw (an MCP server's error).
pub fn line(k: Killed) -> String {
    let Killed { used, ceiling } = k;
    format!(
        "{MEMORY} {used} {} killed: the process tree used {} of memory, over the {} limit ({})",
        ceiling.bytes,
        size(used),
        size(ceiling.bytes),
        origin(ceiling)
    )
}

/// The setting behind a ceiling, and why it is lower if it is.
fn origin(c: Ceiling) -> String {
    let lowered = if c.lowered { format!(", {LOWERED}") } else { String::new() };
    format!("[sandbox] memory_max{lowered}")
}

/// What one of the helper's lines says it killed, if it is the memory line.
pub fn parse(line: &str) -> Option<Killed> {
    let mut f = line.strip_prefix(MEMORY)?.split_whitespace();
    let (used, bytes) = (f.next()?.parse().ok()?, f.next()?.parse().ok()?);
    Some(Killed { used, ceiling: Ceiling { bytes, lowered: line.contains(LOWERED) } })
}

/// What the model reads after its command was killed for memory.
pub fn note(k: Killed) -> String {
    format!(
        "[killed: the command used {} of memory, over the sandbox's {} limit ({}). \
         It (or something it started) kept allocating; do not rerun it as is. Bound the input, \
         stream instead of collecting, or check for an unbounded loop or infinite iterator.]",
        size(k.used),
        size(k.ceiling.bytes),
        origin(k.ceiling)
    )
}

/// Bytes as the nearest binary unit, one decimal.
pub fn size(b: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = b as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 { format!("{b} B") } else { format!("{v:.1} {}", UNITS[u]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_round_trips_and_reads_as_prose() {
        let killed = Killed { used: 3 << 30, ceiling: Ceiling { bytes: 1 << 30, lowered: false } };
        let l = line(killed);
        assert_eq!(parse(&l), Some(killed));
        assert!(!note(killed).contains("lowered"));
        let low = Killed { ceiling: Ceiling { lowered: true, ..killed.ceiling }, ..killed };
        assert_eq!(parse(&line(low)), Some(low));
        assert!(note(low).contains("1.0 GiB limit ([sandbox] memory_max, lowered because other programs"));
        assert!(l.contains("3.0 GiB") && l.contains("1.0 GiB limit"), "{l}");
        assert_eq!(parse("construct-swept 12 sleep"), None);
        assert_eq!(size(512), "512 B");
        assert_eq!(size(1536 << 20), "1.5 GiB");
    }

    /// 2027-01-02, a machine with 125 GiB: a model server and the rest held
    /// 72 GiB, so a command allowed half of RAM took the machine down.
    #[test]
    fn a_share_of_ram_gives_way_to_what_is_already_running() {
        const GIB: u64 = 1 << 30;
        assert_eq!(Ceiling::among(62 * GIB, Some(53 * GIB)), Ceiling { bytes: 159 * GIB / 4, lowered: true });
        assert_eq!(Ceiling::among(62 * GIB, Some(120 * GIB)), Ceiling { bytes: 62 * GIB, lowered: false });
        assert_eq!(Ceiling::among(62 * GIB, None), Ceiling { bytes: 62 * GIB, lowered: false });
        // Nothing to spare: small commands still run, and a low setting holds.
        assert_eq!(Ceiling::among(8 * GIB, Some(0)).bytes, GIB);
        assert_eq!(Ceiling::among(GIB / 2, Some(0)), Ceiling { bytes: GIB / 2, lowered: false });
    }

    #[test]
    fn this_machine_says_what_is_free() {
        let free = available().unwrap();
        assert!(free > 0 && free <= crate::config::physical_memory().unwrap(), "{free}");
        // A size the user wrote is the ceiling whatever else is running.
        assert_eq!(Ceiling::at_start(u64::MAX, false), Ceiling { bytes: u64::MAX, lowered: false });
        assert!(Ceiling::at_start(u64::MAX, true).lowered);
    }
}
