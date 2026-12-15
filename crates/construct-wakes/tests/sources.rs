//! The promise of `FileSource` and `LogSource` to `construct watch` and
//! `construct peer`: started like any `WakeSource`, they turn a burst of
//! file changes or log matches into one bounded event, follow a log across
//! truncation and rotation, resume from a saved cursor without re-alerting,
//! and refuse a path the session policy would refuse. Each test uses real
//! files in its own directory and a fast poll.

use construct_core::config::{Paths, SandboxConfig, WakeTriggerConfig};
use construct_core::wake::{SourceCtx, WakeEvent, WakeSource};
use construct_wakes::{FileSource, LogSource};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::{mpsc, watch};

/// A fresh directory with `work/` (the working directory) and `home/`.
fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("construct-wakes-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("work")).unwrap();
    std::fs::create_dir_all(d.join("home")).unwrap();
    d.canonicalize().unwrap()
}

fn ctx(d: &Path) -> SourceCtx {
    SourceCtx {
        cwd: d.join("work"),
        paths: Paths { home: d.join("home") },
        sandbox: SandboxConfig::default(),
        status: Default::default(),
    }
}

fn log_trigger(path: &str, pattern: &str) -> WakeTriggerConfig {
    WakeTriggerConfig {
        name: "errs".into(),
        kind: "log".into(),
        path: Some(path.into()),
        pattern: Some(pattern.into()),
        every: Some("20ms".into()),
        debounce: Some("150ms".into()),
        ..Default::default()
    }
}

struct Running {
    rx: mpsc::UnboundedReceiver<WakeEvent>,
    stop: watch::Sender<bool>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

fn start(src: &dyn WakeSource, cfg: WakeTriggerConfig, d: &Path) -> Running {
    let (tx, rx) = mpsc::unbounded_channel();
    let (stop, cancel) = watch::channel(false);
    let tasks = src.start(&[cfg], &ctx(d), tx, cancel).unwrap();
    Running { rx, stop, tasks }
}

impl Running {
    async fn next(&mut self) -> WakeEvent {
        match tokio::time::timeout(Duration::from_secs(5), self.rx.recv()).await {
            Ok(Some(e)) => e,
            _ => panic!("no event in 5s"),
        }
    }

    /// Nothing more within `ms`.
    async fn quiet(&mut self, ms: u64) {
        if let Ok(Some(e)) = tokio::time::timeout(Duration::from_millis(ms), self.rx.recv()).await {
            panic!("unexpected event: {}", e.summary);
        }
    }

    async fn stop(self) {
        let _ = self.stop.send(true);
        for t in self.tasks {
            let _ = t.await;
        }
    }
}

fn append(p: &Path, text: &str) {
    std::fs::OpenOptions::new().create(true).append(true).open(p).unwrap().write_all(text.as_bytes()).unwrap();
}

/// Let one poll pass, so a write lands in a later one than the one before it.
async fn poll() {
    tokio::time::sleep(Duration::from_millis(80)).await;
}

#[tokio::test]
async fn a_flood_of_matches_is_one_untrusted_event_with_a_count_and_a_bounded_sample() {
    let d = dir("flood");
    let log = d.join("work/app.log");
    append(&log, "ERROR from before the watch began\n");
    let mut r = start(&LogSource, log_trigger("app.log", "ERROR|5[0-9]{2}"), &d);
    poll().await;
    let mut burst = String::new();
    for i in 0..200 {
        burst.push_str(&format!("GET /x {} ERROR {i}\nGET /ok 200\n", if i % 2 == 0 { 500 } else { 502 }));
    }
    append(&log, &burst);
    let e = r.next().await;
    assert!(e.trust.is_untrusted(), "log lines are always fenced");
    assert_eq!(e.summary, "errs: 200 line(s) matching \"ERROR|5[0-9]{2}\" in app.log");
    assert_eq!((e.data["count"].as_u64(), e.data["omitted"].as_u64()), (Some(200), Some(190)));
    assert_eq!(e.data["first"][0], "GET /x 500 ERROR 0", "the line from before the watch is not reported");
    assert_eq!(e.data["last"][4], "GET /x 502 ERROR 199");
    r.quiet(300).await;
    r.stop().await;
}

#[tokio::test]
async fn a_log_is_followed_across_truncation_and_rotation_and_a_restart_resumes_without_realerting() {
    let d = dir("rotate");
    let log = d.join("work/svc.log");
    append(&log, "boot\n");
    let mut r = start(&LogSource, log_trigger("svc.log", "FAIL"), &d);
    poll().await;
    append(&log, "FAIL one\n");
    assert_eq!(r.next().await.data["first"][0], "FAIL one");

    // copytruncate: the same file, emptied, then written again.
    std::fs::write(&log, "").unwrap();
    poll().await;
    append(&log, "FAIL after truncate\n");
    assert_eq!(r.next().await.data["first"][0], "FAIL after truncate");

    // logrotate: the old file renamed away with one more line written to it
    // first, and a new file in its place.
    append(&log, "FAIL last in old\n");
    std::fs::rename(&log, d.join("work/svc.log.1")).unwrap();
    append(&log, "FAIL first in new\n");
    let e = r.next().await;
    assert_eq!(e.data["first"], serde_json::json!(["FAIL last in old", "FAIL first in new"]), "{}", e.data);
    r.stop().await;

    // Stopped: what is written now is read on the next start, and nothing
    // already read is reported again.
    append(&log, "FAIL while down\n");
    let mut r = start(&LogSource, log_trigger("svc.log", "FAIL"), &d);
    let e = r.next().await;
    assert_eq!((e.data["count"].as_u64(), e.data["first"][0].as_str()), (Some(1), Some("FAIL while down")));
    r.quiet(300).await;
    r.stop().await;
    let cursor = std::fs::read_to_string(d.join("home/wakes/cursors/errs.json")).unwrap();
    assert!(cursor.contains("svc.log"), "{cursor}");
}

#[tokio::test]
async fn a_burst_of_file_changes_is_one_event_once_the_paths_go_quiet() {
    let d = dir("files");
    std::fs::create_dir_all(d.join("work/src")).unwrap();
    std::fs::write(d.join("work/src/a.rs"), "a").unwrap();
    std::fs::write(d.join("work/notes.md"), "n").unwrap();
    let cfg = WakeTriggerConfig {
        name: "src".into(),
        kind: "file".into(),
        path: Some("src/**/*.rs".into()),
        every: Some("20ms".into()),
        debounce: Some("150ms".into()),
        ..Default::default()
    };
    let mut r = start(&FileSource, cfg, &d);
    poll().await;
    std::fs::write(d.join("work/src/a.rs"), "changed").unwrap();
    poll().await;
    std::fs::write(d.join("work/src/b.rs"), "b").unwrap();
    std::fs::write(d.join("work/notes.md"), "not watched").unwrap();
    let e = r.next().await;
    assert_eq!(e.summary, "src: 2 file(s) changed: created src/b.rs; modified src/a.rs");
    assert!(e.trust.is_untrusted(), "file names are untrusted unless the trigger says otherwise");
    r.quiet(300).await;
    r.stop().await;
}

#[test]
fn a_path_the_session_could_not_read_is_refused_with_how_to_allow_it() {
    let d = dir("outside");
    let outside = d.join("elsewhere.log");
    std::fs::write(&outside, "").unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    let (_stop, cancel) = watch::channel(false);
    let cfg = log_trigger(&outside.display().to_string(), "x");
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let _guard = rt.enter();
    let Err(e) = LogSource.start(&[cfg], &ctx(&d), tx, cancel) else { panic!("outside the policy must fail") };
    assert!(e.to_string().contains("[sandbox] allow_read"), "{e}");
}
