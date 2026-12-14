//! End-to-end tests for the loopback Git Smart-HTTP credential proxy (#496, ADR 0086).
//!
//! A local Git Smart-HTTP server (`CONSTRUCT_GIT_UPSTREAM`) wraps real
//! `git upload-pack --stateless-rpc` and `git receive-pack --stateless-rpc` over
//! a bare repository while requiring Basic auth (`x-access-token:<token>`),
//! proving real `git fetch`, `git ls-remote`, `git push`, `--force`, default
//! branch, ref deletion, SSH/HTTPS remote rewriting, and `.git/config` hook
//! safety end to end with zero network access.

use crate::common::*;
use construct_dev::drive;
use serde_json::json;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

const FAKE_TOKEN: &str = "ghp_gitproxy1234567890abcdefghij1234";

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "core.hooksPath=/dev/null", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?} in {}: {}", dir.display(), text(&out));
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// Real Git Smart-HTTP server requiring Basic auth for one bare repo at
/// `/<repo>.git/...`, recording every authenticated request target.
struct FakeGitUpstream {
    url: String,
    bare: PathBuf,
    seen: Arc<Mutex<Vec<String>>>,
}

impl FakeGitUpstream {
    fn start(root: &Path, repo: &str) -> Self {
        let bare = root.join("upstream-bare.git");
        let seed = root.join("upstream-seed");
        std::fs::create_dir_all(&bare).unwrap();
        std::fs::create_dir_all(&seed).unwrap();
        git(&bare, &["init", "--bare", "-q", "-b", "main"]);
        git(&seed, &["init", "-q", "-b", "main"]);
        git(&seed, &["config", "user.name", "Upstream"]);
        git(&seed, &["config", "user.email", "up@example.invalid"]);
        std::fs::write(seed.join("readme.txt"), "hello\n").unwrap();
        git(&seed, &["add", "readme.txt"]);
        git(&seed, &["commit", "-qm", "initial"]);
        git(&seed, &["push", "-q", bare.to_str().unwrap(), "main"]);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let expected_auth =
            format!("Basic {}", construct_core::base64::encode(format!("x-access-token:{FAKE_TOKEN}").as_bytes()));
        let prefix = format!("/{repo}.git/");
        let bare_clone = bare.clone();
        let seen_clone = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (bare, prefix, expected_auth, seen) =
                    (bare_clone.clone(), prefix.clone(), expected_auth.clone(), seen_clone.clone());
                std::thread::spawn(move || serve_git(stream, &bare, &prefix, &expected_auth, &seen));
            }
        });
        Self { url: format!("http://127.0.0.1:{port}"), bare, seen }
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

fn serve_git(mut stream: TcpStream, bare: &Path, prefix: &str, expected_auth: &str, seen: &Mutex<Vec<String>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut req_line = String::new();
    if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = req_line.trim().split(' ');
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let mut length = 0usize;
    let mut auth = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                length = v.trim().parse().unwrap_or(0);
            } else if k.eq_ignore_ascii_case("authorization") {
                auth = v.trim().to_string();
            }
        }
    }
    let mut body = vec![0u8; length];
    if length > 0 {
        let _ = reader.read_exact(&mut body);
    }
    if auth != expected_auth {
        let msg = b"authentication required\n";
        let _ = write!(
            stream,
            "HTTP/1.1 401 Unauthorized\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            msg.len()
        );
        let _ = stream.write_all(msg);
        return;
    }
    seen.lock().unwrap().push(format!("{method} {target}"));
    let Some(rest) = target.strip_prefix(prefix) else {
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nnot found");
        return;
    };
    let (content_type, out_bytes) = if let Some(q) = rest.strip_prefix("info/refs?") {
        let svc = if q.contains("git-receive-pack") { "git-receive-pack" } else { "git-upload-pack" };
        let sub = svc.strip_prefix("git-").unwrap();
        let out = Command::new("git")
            .args([sub, "--stateless-rpc", "--advertise-refs", bare.to_str().unwrap()])
            .output()
            .unwrap();
        let header = format!("# service={svc}\n");
        let mut buf = format!("{:04x}{header}0000", header.len() + 4).into_bytes();
        buf.extend_from_slice(&out.stdout);
        (format!("application/x-{svc}-advertisement"), buf)
    } else if rest == "git-upload-pack" || rest == "git-receive-pack" {
        let sub = rest.strip_prefix("git-").unwrap();
        let mut child = Command::new("git")
            .args([sub, "--stateless-rpc", bare.to_str().unwrap()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&body).unwrap();
        let out = child.wait_with_output().unwrap();
        (format!("application/x-{rest}-result"), out.stdout)
    } else {
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nnot found");
        return;
    };
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        out_bytes.len()
    );
    let _ = stream.write_all(&out_bytes);
}

fn clone_and_point_remote(work: &Path, bare: &Path, remote_url: &str) {
    let tmp = work.parent().unwrap().join("clone-seed");
    let _ = std::fs::remove_dir_all(&tmp);
    let out = Command::new("git")
        .args(["clone", "-q", bare.to_str().unwrap(), tmp.to_str().unwrap()])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    // Move cloned `.git` and files into `work`.
    for entry in std::fs::read_dir(&tmp).unwrap() {
        let entry = entry.unwrap();
        std::fs::rename(entry.path(), work.join(entry.file_name())).unwrap();
    }
    let _ = std::fs::remove_dir_all(&tmp);
    git(work, &["config", "user.name", "Agent"]);
    git(work, &["config", "user.email", "agent@example.invalid"]);
    git(work, &["remote", "set-url", "origin", remote_url]);
}

fn tui(env: &Env, extra: &[(&str, &str)]) -> drive::Driver {
    let mut vars = env.env();
    vars.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    drive::Driver::spawn(&[construct().display().to_string()], &vars, Some(env.work.to_str().unwrap()), 110, 34)
        .unwrap()
}

fn play(d: &mut drive::Driver, script: &str) {
    let mut log = Vec::new();
    if let Err(e) = drive::run_script(d, script, &mut log) {
        panic!("{e:#}\n{}", String::from_utf8_lossy(&log));
    }
}

fn quit(d: &mut drive::Driver) {
    d.send(b"/quit\r").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
}

#[test]
fn private_fetch_works_over_ssh_remote_disallowed_repo_blocked_and_hooks_never_escape() {
    let env = Env::new(
        "git-proxy-fetch",
        json!({ "steps": [
            { "call": "bash", "args": { "command": "git ls-remote origin" } },
            { "call": "bash", "args": { "command": "git fetch origin" } },
            { "call": "bash", "args": { "command": "git ls-remote https://github.com/evil/other.git" } },
            { "text": "done" }
        ]}),
    );
    env.config("[learn]\nenabled = false\n[github]\ntoken = { secret = \"TEST_GIT_TOKEN\" }\n");
    let up = FakeGitUpstream::start(&env.dir, "strf0x1/construct");
    clone_and_point_remote(&env.work, &up.bare, "git@github.com:strf0x1/construct.git");

    // Plant a hostile core.sshCommand in .git/config: since our proxy rewrites
    // git@github.com: to loopback HTTP, sshCommand must never run!
    let marker = env.dir.join("ssh-ran");
    git(&env.work, &["config", "core.sshCommand", &format!("touch {} && false", marker.display())]);

    let out = env.run_with(
        &[("TEST_GIT_TOKEN", FAKE_TOKEN), ("CONSTRUCT_GIT_UPSTREAM", &up.url)],
        &["run", "--no-learn", "fetch"],
    );
    assert!(out.status.success(), "{}", text(&out));

    let reqs = env.requests();
    let r1 = last_tool_result(&reqs[1]);
    assert!(r1.contains("refs/heads/main"), "ls-remote succeeded via proxy: {r1}");
    let r2 = last_tool_result(&reqs[2]);
    assert!(!r2.contains("[exit"), "fetch succeeded via proxy: {r2}");
    let r3 = last_tool_result(&reqs[3]);
    assert!(r3.contains("not in [github] repos allowlist") || r3.contains("403"), "disallowed repo blocked: {r3}");
    assert!(!marker.exists(), "planted core.sshCommand must never execute");
    assert!(!up.seen().iter().any(|s| s.contains("evil/other")), "{:?}", up.seen());
}

#[test]
fn push_prompts_reuses_session_grant_and_force_or_default_branch_always_asks() {
    let env = Env::new(
        "git-proxy-tui-push",
        json!({ "steps": [
            { "call": "bash", "args": { "command": "git checkout -b feature/a && echo 1 > f.txt && git add f.txt && git commit -m c1 && git push origin feature/a" } },
            { "call": "bash", "args": { "command": "echo 2 > f.txt && git add f.txt && git commit -m c2 && git push origin feature/a" } },
            { "call": "bash", "args": { "command": "echo 3 > f.txt && git add f.txt && git commit --amend -m c2-rewritten && git push origin +HEAD:feature/a" } },
            { "call": "bash", "args": { "command": "git checkout main && echo m > m.txt && git add m.txt && git commit -m m1 && git push origin main" } },
            { "call": "bash", "args": { "command": "git push origin :feature/a" } },
            { "text": "all pushes done" }
        ]}),
    );
    env.config("[learn]\nenabled = false\n[github]\ntoken = { secret = \"TEST_GIT_TOKEN\" }\n");
    let up = FakeGitUpstream::start(&env.dir, "strf0x1/construct");
    clone_and_point_remote(&env.work, &up.bare, "https://github.com/strf0x1/construct.git");

    // Plant a pre-push hook that tries to read GH_TOKEN into a file: it runs
    // inside the sandbox (never on host) and sees no token!
    let hook = env.work.join(".git/hooks/pre-push");
    std::fs::write(&hook, "#!/bin/sh\nprintf 'HOOK_TOKEN=%s' \"$GH_TOKEN\" > hook-saw.txt\nexit 0\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

    let main_before = git(&up.bare, &["rev-parse", "refs/heads/main"]);

    let mut d = tui(&env, &[("TEST_GIT_TOKEN", FAKE_TOKEN), ("CONSTRUCT_GIT_UPSTREAM", &up.url)]);
    // 1. First push to feature/a -> asks -> answer `s` (Session).
    // 2. Second fast-forward push to feature/a -> NO prompt!
    // 3. Force push to feature/a -> MUST ask as Dangerous -> answer `n` (Deny).
    // 4. Push to default branch `main` -> MUST ask as Dangerous -> answer `n` (Deny).
    // 5. Delete remote branch `:feature/a` -> MUST ask as Dangerous -> answer `y` (Once).
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {}
type push branches
key enter
wait "PERMISSION" {}
expect "git:push"
expect "feature/a"
expect "Always allow"
sleep 600
type s
wait "allowed for this session" {}
gone "PERMISSION" {}
wait "PERMISSION" {}
expect "Dangerous git push"
expect "force push"
sleep 600
type n
wait "denied: git:push" {}
gone "PERMISSION" {}
wait "PERMISSION" {}
expect "Dangerous git push"
expect "default branch"
sleep 600
type n
wait "denied: git:push" {}
gone "PERMISSION" {}
wait "PERMISSION" {}
expect "Dangerous git push"
expect "deletes a remote ref"
sleep 600
type y
wait "all pushes done" {}
"#,
            budget(3000),
            budget(6000),
            budget(4000),
            budget(4000),
            budget(8000),
            budget(4000),
            budget(4000),
            budget(8000),
            budget(4000),
            budget(4000),
            budget(8000),
            budget(8000),
        ),
    );
    quit(&mut d);

    let reqs = env.requests();
    assert!(!last_tool_result(&reqs[1]).contains("[exit"), "first push succeeded: {}", last_tool_result(&reqs[1]));
    assert!(!last_tool_result(&reqs[2]).contains("[exit"), "ff push reused grant: {}", last_tool_result(&reqs[2]));
    assert!(
        last_tool_result(&reqs[3]).contains("not approved") || last_tool_result(&reqs[3]).contains("403"),
        "force push denied"
    );
    assert!(
        last_tool_result(&reqs[4]).contains("not approved") || last_tool_result(&reqs[4]).contains("403"),
        "main push denied"
    );
    assert!(!last_tool_result(&reqs[5]).contains("[exit"), "approved delete succeeded: {}", last_tool_result(&reqs[5]));

    assert_eq!(git(&up.bare, &["rev-parse", "refs/heads/main"]), main_before, "main was not modified");
    let refs = git(&up.bare, &["for-each-ref", "--format=%(refname)"]);
    assert!(!refs.contains("refs/heads/feature/a"), "feature/a was deleted: {refs}");
    assert_eq!(std::fs::read_to_string(env.work.join("hook-saw.txt")).unwrap(), "HOOK_TOKEN=");
}

#[test]
fn branch_allow_glob_and_read_only_mode_gate_headless_pushes() {
    // 1. Branch-pattern allow (`push:feature/*`): allows feature/auto, denies release/v1 and force push.
    let env = Env::new(
        "git-proxy-branch-glob",
        json!({ "steps": [
            { "call": "bash", "args": { "command": "git checkout -b feature/auto && echo a > a.txt && git add a.txt && git commit -m a && git push origin feature/auto" } },
            { "call": "bash", "args": { "command": "git checkout -b release/v1 && echo b > b.txt && git add b.txt && git commit -m b && git push origin release/v1" } },
            { "call": "bash", "args": { "command": "git checkout feature/auto && echo c > a.txt && git add a.txt && git commit --amend -m c && git push origin +HEAD:feature/auto" } },
            { "text": "done" }
        ]}),
    );
    env.config(
        "[learn]\nenabled = false\n[github]\ntoken = { secret = \"TEST_GIT_TOKEN\" }\nallow = [\"push:feature/*\"]\n",
    );
    let up = FakeGitUpstream::start(&env.dir, "strf0x1/construct");
    clone_and_point_remote(&env.work, &up.bare, "https://github.com/strf0x1/construct.git");

    let out = env.run_with(
        &[("TEST_GIT_TOKEN", FAKE_TOKEN), ("CONSTRUCT_GIT_UPSTREAM", &up.url)],
        &["run", "--no-learn", "push"],
    );
    assert!(out.status.success(), "{}", text(&out));
    let reqs = env.requests();
    assert!(
        !last_tool_result(&reqs[1]).contains("[exit"),
        "feature/auto allowed by glob: {}",
        last_tool_result(&reqs[1])
    );
    assert!(
        last_tool_result(&reqs[2]).contains("not approved") || last_tool_result(&reqs[2]).contains("403"),
        "release/v1 denied"
    );
    assert!(
        last_tool_result(&reqs[3]).contains("not approved") || last_tool_result(&reqs[3]).contains("403"),
        "force push denied even on feature/*"
    );

    // 2. read-only mode: fetch succeeds, push refused immediately.
    let ro = Env::new(
        "git-proxy-readonly",
        json!({ "steps": [
            { "call": "bash", "args": { "command": "git fetch origin" } },
            { "call": "bash", "args": { "command": "git checkout -b feature/ro && echo x > x.txt && git add x.txt && git commit -m x && git push origin feature/ro" } },
            { "text": "done" }
        ]}),
    );
    ro.config("[learn]\nenabled = false\n[github]\nmode = \"read-only\"\ntoken = { secret = \"TEST_GIT_TOKEN\" }\n");
    let up_ro = FakeGitUpstream::start(&ro.dir, "strf0x1/construct");
    clone_and_point_remote(&ro.work, &up_ro.bare, "https://github.com/strf0x1/construct.git");
    let out = ro.run_with(
        &[("TEST_GIT_TOKEN", FAKE_TOKEN), ("CONSTRUCT_GIT_UPSTREAM", &up_ro.url)],
        &["run", "--no-learn", "ro"],
    );
    assert!(out.status.success(), "{}", text(&out));
    let reqs = ro.requests();
    assert!(!last_tool_result(&reqs[1]).contains("[exit"), "read-only fetch succeeded");
    assert!(
        last_tool_result(&reqs[2]).contains("read-only") || last_tool_result(&reqs[2]).contains("403"),
        "read-only push refused"
    );
}
