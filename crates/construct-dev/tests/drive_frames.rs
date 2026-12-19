//! The driver reads whole frames: a synchronized update the pty delivers in
//! pieces is shown only once it ends, so a `wait` on a frame's first rows and
//! an `expect` on its last can't see half a frame. Before this, that race
//! failed `inspector::edits_fold_and_reopen_…` on slow macOS runners.

use construct_dev::drive;

/// `sh -c script` on a pty, 60x10.
fn sh(script: &str) -> drive::Driver {
    let cmd = ["/bin/sh".to_string(), "-c".into(), script.into()];
    drive::Driver::spawn(&cmd, &[], None, 60, 10).unwrap()
}

fn play(d: &mut drive::Driver, script: &str) -> Result<(), String> {
    let mut log = Vec::new();
    drive::run_script(d, script, &mut log).map(|_| ()).map_err(|e| format!("{e:#}\n{}", String::from_utf8_lossy(&log)))
}

#[test]
fn a_frame_split_across_reads_is_seen_whole() {
    // The first row, a pause the reader can't miss, then the rest of the frame.
    let mut d = sh(r#"printf '\033[?2026h\033[2J\033[HHEADER\r\n'; sleep 0.5; printf 'FOOTER\033[?2026l'; sleep 5"#);
    play(&mut d, "wait HEADER 5000\nexpect FOOTER\n").unwrap();
    d.kill();
}

#[test]
fn an_update_that_never_ends_is_still_shown() {
    // Terminals time an open update out; so does the driver, rather than
    // freezing on the last whole frame.
    let mut d = sh(r#"printf 'BEFORE\r\n\033[?2026hSTUCK'; sleep 5"#);
    play(&mut d, "wait BEFORE 5000\nwait STUCK 5000\n").unwrap();
    d.kill();
}
