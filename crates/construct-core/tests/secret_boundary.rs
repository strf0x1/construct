//! Contract: the unified secret-file deny list, `.env` keys-only `read` view,
//! pre-exec shell secret detection, expanded protected host roots, and
//! exact-value + pattern output redaction (#450).

use construct_core::config::{MemoryConfig, Paths, SandboxConfig, ToolsConfig};
use construct_core::guard::Redactor;
use construct_core::memory::Store;
use construct_core::permission::{outside, protected};
use construct_core::sandbox::{Policy, open};
use construct_core::tools::{Catalog, Ctx};
use serde_json::json;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

struct Fixture {
    root: PathBuf,
    work: PathBuf,
    outside_dir: PathBuf,
    paths: Paths,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("construct-secret-contract-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let work = root.join("work");
        let outside_dir = root.join("outside");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();
        let root = root.canonicalize().unwrap();
        let work = root.join("work");
        let outside_dir = root.join("outside");
        let paths = Paths { home: root.join("home") };
        Self { root, work, outside_dir, paths }
    }

    fn put(&self, base: &Path, rel: &str, text: &str) -> PathBuf {
        let p = base.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
        p
    }

    fn policy(&self, cfg: &SandboxConfig) -> Policy {
        Policy::new(cfg, &self.work, &self.paths)
    }

    fn ctx(&self, policy: Policy) -> (Ctx, Catalog) {
        let memory = Store::new(&self.paths, &MemoryConfig::default());
        let (_tx, rx) = tokio::sync::watch::channel(false);
        let ctx = Ctx::new(self.work.clone(), self.paths.clone(), memory, rx, policy);
        let catalog = Catalog::build(&ToolsConfig::default(), None).unwrap();
        (ctx, catalog)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn secret_paths_and_symlinks_are_blocked_by_policy_and_open() {
    let f = Fixture::new("paths");
    let env_file = f.put(&f.work, ".env", "API_KEY=super_secret_123456\n");
    let env_local = f.put(&f.work, ".env.local", "DB_PASS=other_secret_123456\n");
    let key_file = f.put(&f.work, "certs/server.key", "PRIVATE\n");
    let pem_file = f.put(&f.work, "certs/ca.pem", "PEM\n");
    let ssh_key = f.put(&f.work, "id_ed25519", "KEY\n");
    let creds = f.put(&f.work, "gcp-credentials.json", "{}\n");
    let secret_yml = f.put(&f.work, "app-secrets.yaml", "a: b\n");
    let npmrc = f.put(&f.work, ".npmrc", "//reg/:_authToken=abc\n");
    let example = f.put(&f.work, ".env.example", "API_KEY=<your-key>\n");
    let sample = f.put(&f.work, ".env.sample", "API_KEY=\n");
    let template = f.put(&f.work, ".env.template", "API_KEY=\n");
    let dist = f.put(&f.work, ".env.dist", "API_KEY=\n");
    let plain = f.put(&f.work, "plain.txt", "safe content\n");

    // Symlink with an innocent name pointing to `.env` and a `.env.*` symlink
    // pointing to a plain file must both be blocked.
    let link_to_env = f.work.join("innocent.txt");
    symlink(&env_file, &link_to_env).unwrap();
    let env_link = f.work.join(".env.prod");
    symlink(&plain, &env_link).unwrap();

    let policy = f.policy(&SandboxConfig::default());
    for blocked in
        [&env_file, &env_local, &key_file, &pem_file, &ssh_key, &creds, &secret_yml, &npmrc, &link_to_env, &env_link]
    {
        assert!(policy.check_read(blocked).is_err(), "check_read should deny {}", blocked.display());
        assert!(policy.check_write(blocked).is_err(), "check_write should deny {}", blocked.display());
        assert!(open::read_file(&policy, blocked).is_err(), "open::read_file should deny {}", blocked.display());
        assert!(
            open::write_file(&policy, blocked, b"x").is_err(),
            "open::write_file should deny {}",
            blocked.display()
        );
    }
    for ok in [&example, &sample, &template, &dist, &plain] {
        assert!(policy.check_read(ok).is_ok(), "check_read should allow {}", ok.display());
        assert!(open::read_file(&policy, ok).is_ok(), "open::read_file should allow {}", ok.display());
    }

    // Custom `[sandbox] deny_read` adds globs and `!` negates defaults.
    let custom_file = f.put(&f.work, "prod.vault", "VAULT\n");
    let cfg = SandboxConfig { deny_read: vec!["*.vault".into(), "!.env.local".into()], ..Default::default() };
    let custom_policy = f.policy(&cfg);
    assert!(custom_policy.check_read(&custom_file).is_err());
    assert!(custom_policy.check_read(&env_local).is_ok());
    assert!(custom_policy.check_read(&env_file).is_err());

    // Explicit file path in `[sandbox] allow_read` opens that exact file;
    // a directory entry in `allow_read` still denies `.env` inside it.
    let outside_env = f.put(&f.outside_dir, ".env", "OUTSIDE=1234567890\n");
    let cfg_dir = SandboxConfig { allow_read: vec![f.outside_dir.display().to_string()], ..Default::default() };
    let dir_policy = f.policy(&cfg_dir);
    assert!(dir_policy.check_read(&outside_env).is_err(), "folder allow_read must not open .env");

    let cfg_file = SandboxConfig { allow_read: vec![outside_env.display().to_string()], ..Default::default() };
    let file_policy = f.policy(&cfg_file);
    assert!(file_policy.check_read(&outside_env).is_ok(), "explicit file allow_read opens it");
}

#[tokio::test(flavor = "multi_thread")]
async fn dotenv_read_returns_keys_only_and_other_file_tools_obey_boundary() {
    let f = Fixture::new("tools");
    let secret = "live_secret_token_987654321";
    let comment_secret = "old_commented_password_5555";
    f.put(
        &f.work,
        ".env",
        &format!(
            "# {comment_secret}\n\
             API_KEY=\"{secret}\"\n\
             PRIVATE_KEY=\"-----BEGIN PRIVATE KEY-----\n\
             FAKE_INNER_KEY=should_not_appear\n\
             -----END PRIVATE KEY-----\"\n\
             export DB_PASS='single_quoted_secret_1234'\n"
        ),
    );
    f.put(&f.work, ".env.example", "API_KEY=<set-me>\n");
    f.put(&f.work, "server.key", "RAW_KEY_DATA_999999\n");
    f.put(&f.work, "src/app.txt", "hello world\n");
    let outside_env = f.put(&f.outside_dir, ".env", "OUTSIDE_SECRET=outside_val_123456\n");

    let policy = f.policy(&SandboxConfig::default());
    let (ctx, catalog) = f.ctx(policy);

    // `read` on workspace `.env` returns keys only, stripping comments and multiline values.
    let env_view = catalog.call(&ctx, "read", &json!({ "path": ".env" }).to_string()).await.unwrap().text;
    assert!(env_view.contains("API_KEY=<redacted>"), "{env_view}");
    assert!(env_view.contains("PRIVATE_KEY=<redacted>"), "{env_view}");
    assert!(env_view.contains("DB_PASS=<redacted>"), "{env_view}");
    assert!(!env_view.contains(secret), "{env_view}");
    assert!(!env_view.contains(comment_secret), "{env_view}");
    assert!(!env_view.contains("FAKE_INNER_KEY"), "{env_view}");
    assert!(!env_view.contains("single_quoted_secret"), "{env_view}");

    // `read` on `.env.example` shows full contents.
    let ex_view = catalog.call(&ctx, "read", &json!({ "path": ".env.example" }).to_string()).await.unwrap().text;
    assert!(ex_view.contains("API_KEY=<set-me>"), "{ex_view}");

    // `read` on non-`.env` secret file or outside-workspace `.env` is refused.
    assert!(catalog.call(&ctx, "read", &json!({ "path": "server.key" }).to_string()).await.is_err());
    assert!(
        catalog.call(&ctx, "read", &json!({ "path": outside_env.display().to_string() }).to_string()).await.is_err()
    );

    // `grep` skips secret files in tree walks AND refuses direct file targets.
    let tree_grep =
        catalog.call(&ctx, "grep", &json!({ "pattern": "live_secret|RAW_KEY" }).to_string()).await.unwrap().text;
    assert!(tree_grep.starts_with("no matches in ") && tree_grep.contains("credential files"), "{tree_grep}");
    assert!(!tree_grep.contains(".env"), "which secret files were skipped is not said: {tree_grep}");
    assert!(catalog.call(&ctx, "grep", &json!({ "pattern": "API_KEY", "path": ".env" }).to_string()).await.is_err());

    // `glob` hides secret files while keeping `.env.example`.
    let glob_out = catalog.call(&ctx, "glob", &json!({ "pattern": ".env*" }).to_string()).await.unwrap().text;
    assert!(glob_out.contains(".env.example"), "{glob_out}");
    assert!(!glob_out.lines().any(|l| l.trim() == ".env"), "{glob_out}");

    // `edit` and `write` refuse secret files.
    assert!(
        catalog
            .call(&ctx, "edit", &json!({ "path": ".env", "old_string": "API_KEY", "new_string": "X" }).to_string())
            .await
            .is_err()
    );
    assert!(catalog.call(&ctx, "write", &json!({ "path": "new.key", "content": "x" }).to_string()).await.is_err());
}

#[test]
fn named_shell_check_catches_workspace_secret_files_and_globs() {
    let f = Fixture::new("named");
    let env = f.put(&f.work, ".env", "A=12345678\n");
    let env_local = f.put(&f.work, ".env.local", "B=12345678\n");
    let key = f.put(&f.work, "certs/server.key", "KEY\n");
    f.put(&f.work, ".env.example", "A=\n");
    f.put(&f.work, "src/main.rs", "fn main() {}\n");
    let link = f.work.join("alias.txt");
    symlink(&env, &link).unwrap();

    let policy = f.policy(&SandboxConfig::default());
    for (cmd, expected) in [
        ("cat .env", &env),
        ("head -n 20 .env.local", &env_local),
        ("grep API_KEY ./.env", &env),
        ("cat '.env'", &env),
        ("cat < .env", &env),
        ("tool --env-file=.env", &env),
        ("cat .env*", &env),
        ("cat certs/server.key", &key),
        ("cat alias.txt", &env),
    ] {
        let out = outside(&policy, cmd, &f.work);
        assert!(out.secret.contains(expected), "expected `{cmd}` to flag {}, got {out:?}", expected.display());
    }

    for allowed in ["cat .env.example", "cargo test", "ls *", "cat src/main.rs", "echo hello"] {
        let out = outside(&policy, allowed, &f.work);
        assert!(out.secret.is_empty(), "expected `{allowed}` to allow, got {out:?}");
    }
}

#[test]
fn redactor_refreshes_on_mtime_skips_trivial_and_matches_encoded_forms() {
    let f = Fixture::new("redactor");
    let raw = "s3cr3t/val+with=chars99";
    f.put(
        &f.work,
        ".env",
        &format!(
            "APP_ENV=development\n\
             PORT=8080\n\
             HOST=localhost\n\
             LOCAL_URL=http://localhost:3000\n\
             STRIPE_SECRET={raw}\n"
        ),
    );
    let redactor = Redactor::for_workspace(f.work.clone());

    // Trivial values are never redacted.
    let safe = "running in development on http://localhost:3000 port 8080";
    let res = redactor.redact(safe);
    assert_eq!(res.count, 0, "{}", res.text);
    assert_eq!(res.text, safe);

    // Raw, base64, and URL-encoded forms of the real secret are all scrubbed.
    // base64("s3cr3t/val+with=chars99") = "czNjcjN0L3ZhbCt3aXRoPWNoYXJzOTk="
    let b64 = "czNjcjN0L3ZhbCt3aXRoPWNoYXJzOTk=";
    let url = "s3cr3t%2Fval%2Bwith%3Dchars99";
    let leaked = format!("raw={raw} b64={b64} url={url} key=ghp_abcdefghijklmnopqrstuvwxyz0123");
    let scrubbed = redactor.redact(&leaked);
    assert_eq!(scrubbed.count, 4, "{}", scrubbed.text);
    assert!(!scrubbed.text.contains(raw));
    assert!(!scrubbed.text.contains(b64));
    assert!(!scrubbed.text.contains(url));
    assert!(!scrubbed.text.contains("ghp_abcdefghijklmnopqrstuvwxyz0123"));
    assert_eq!(
        scrubbed.text,
        "raw=[REDACTED:STRIPE_SECRET] b64=[REDACTED:STRIPE_SECRET] url=[REDACTED:STRIPE_SECRET] key=[REDACTED:API_KEY]"
    );

    // Updating `.env` with a new value refreshes the vault automatically.
    let rotated = "rotated_secret_token_777777";
    f.put(&f.work, ".env", &format!("STRIPE_SECRET={raw}\nROTATED_KEY={rotated}\n"));
    let after = redactor.redact(&format!("got {rotated}"));
    assert_eq!(after.count, 1, "{}", after.text);
    assert_eq!(after.text, "got [REDACTED:ROTATED_KEY]");
}

#[test]
fn expanded_protected_host_roots_are_marked_protected() {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    for rel in [
        ".ssh/id_ed25519",
        ".gnupg/secring.gpg",
        ".aws/credentials",
        ".kube/config",
        ".docker/config.json",
        ".config/gh/hosts.yml",
        ".netrc",
        ".npmrc",
        ".pypirc",
        ".git-credentials",
    ] {
        let p = home.join(rel);
        assert!(protected(&p), "expected protected: {rel}");
    }
}
