//! Contract: grep's output does not depend on thread timing. It lists matches
//! in path order, counts every match even past the cap, honours `include`,
//! `.gitignore` and hidden files, and says so when it truncates. An empty
//! answer, from grep or glob, says what was not searched.

use construct_core::config::{MemoryConfig, Paths, SandboxConfig, ToolsConfig};
use construct_core::memory::Store;
use construct_core::sandbox::Policy;
use construct_core::tools::{Catalog, Ctx, ToolError};
use serde_json::{Value, json};
use std::path::PathBuf;

struct Fixture {
    root: PathBuf,
    ctx: Ctx,
    catalog: Catalog,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("construct-grep-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let paths = Paths { home: root.join("home") };
        let memory = Store::new(&paths, &MemoryConfig::default());
        let sandbox = Policy::new(&SandboxConfig::default(), &work, &paths);
        let (_tx, rx) = tokio::sync::watch::channel(false);
        let ctx = Ctx::new(work, paths, memory, rx, sandbox);
        let catalog = Catalog::build(&ToolsConfig::default(), None).unwrap();
        Self { root, ctx, catalog }
    }

    fn put(&self, rel: &str, text: &str) {
        let p = self.ctx.cwd().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    async fn grep(&self, args: Value) -> String {
        self.call("grep", args).await.unwrap()
    }

    async fn call(&self, tool: &str, args: Value) -> Result<String, ToolError> {
        self.catalog.call(&self.ctx, tool, &args.to_string()).await.map(|o| o.text)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn lists_matches_in_path_order_and_counts_past_the_cap() {
    let f = Fixture::new("order");
    // 60 files in 6 directories, 5 matching lines each: 300 matches, 200 shown.
    for d in 0..6 {
        for n in 0..10 {
            f.put(&format!("d{d}/f{n}.txt"), "needle\nother\nneedle\nneedle x\nneedle\nneedle\n");
        }
    }
    let first = f.grep(json!({ "pattern": "needle" })).await;
    let lines: Vec<&str> = first.lines().collect();
    assert_eq!(lines.len(), 201, "{first}");
    assert_eq!(lines[0], "d0/f0.txt:1: needle");
    assert_eq!(lines[1], "d0/f0.txt:3: needle");
    assert_eq!(lines[200], "… 300 matches in 60 files, showing 200. Narrow the pattern or path.");
    let paths: Vec<&str> = lines[..200].iter().map(|l| l.split(':').next().unwrap()).collect();
    assert!(paths.windows(2).all(|w| w[0] <= w[1]), "not in path order: {first}");
    for _ in 0..10 {
        assert_eq!(f.grep(json!({ "pattern": "needle" })).await, first, "output changed between runs");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn honours_include_gitignore_hidden_and_a_single_file() {
    let f = Fixture::new("filters");
    f.put("src/a.rs", "let needle = 1;\n");
    f.put("src/b.py", "needle = 2\n");
    f.put("docs/n.md", "NEEDLE\n");
    f.put("target/out.rs", "needle\n");
    f.put(".hidden/x.rs", "needle\n");
    f.put(".gitignore", "target/\n");
    assert_eq!(f.grep(json!({ "pattern": "needle", "include": "*.rs" })).await, "src/a.rs:1: let needle = 1;");
    assert_eq!(
        f.grep(json!({ "pattern": "needle" })).await,
        "src/a.rs:1: let needle = 1;\nsrc/b.py:1: needle = 2",
        "target/ is ignored and .hidden/ is skipped"
    );
    assert!(f.grep(json!({ "pattern": "needle", "ignore_case": true })).await.contains("docs/n.md:1: NEEDLE"));
    assert_eq!(f.grep(json!({ "pattern": "needle", "path": "src/b.py" })).await, "src/b.py:1: needle = 2");
    assert_eq!(f.grep(json!({ "pattern": "nothing here", "path": "src/b.py" })).await, "no matches");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_search_says_what_it_did_not_look_at() {
    let f = Fixture::new("empty");
    f.put("src/a.rs", "plain\n");
    f.put("src/b.rs", "plain\n");
    f.put(".github/workflows/ci.yml", "needle\n");
    f.put("target/out.rs", "needle\n");
    f.put(".gitignore", "target/\n");
    f.put("logo.bin", "\0\0needle\n");

    let out = f.grep(json!({ "pattern": "needle" })).await;
    assert_eq!(
        out,
        "no matches in the 2 files searched. Not searched: hidden, gitignored and credential files, 1 binary. \
         To look in a hidden or ignored folder, pass it as path."
    );
    // The way out it names is a real one, for both kinds of folder.
    let hidden = f.grep(json!({ "pattern": "needle", "path": ".github" })).await;
    assert_eq!(hidden, ".github/workflows/ci.yml:1: needle");
    assert_eq!(f.grep(json!({ "pattern": "needle", "path": "target" })).await, "target/out.rs:1: needle");

    let out = f.grep(json!({ "pattern": "needle", "include": "*.yml" })).await;
    assert!(out.starts_with("no matches: no text file fits include *.yml. Not searched: hidden"), "{out}");
    let out = f.grep(json!({ "pattern": "needle", "path": "logo.bin" })).await;
    assert_eq!(out, "not searched: logo.bin is a binary file");

    let out = f.call("glob", json!({ "pattern": "**/*.yml" })).await.unwrap();
    assert!(out.starts_with("no files matched. Not listed: hidden, gitignored and credential files."), "{out}");
    assert_eq!(
        f.call("glob", json!({ "pattern": "**/*.yml", "path": ".github" })).await.unwrap(),
        ".github/workflows/ci.yml"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_search_in_a_place_that_does_not_exist_is_an_error() {
    let f = Fixture::new("missing");
    f.put("a.txt", "needle\n");
    for (tool, pattern) in [("grep", "needle"), ("glob", "*.txt")] {
        let e = f.call(tool, json!({ "pattern": pattern, "path": "no/such/dir" })).await.unwrap_err();
        assert_eq!(e.code, "not_found", "{tool}");
        assert!(e.message.contains("no/such/dir does not exist"), "{tool}: {}", e.message);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_latin_1_line_is_a_match_and_does_not_end_the_file() {
    let f = Fixture::new("latin1");
    std::fs::write(f.ctx.cwd().join("old.txt"), b"needle caf\xe9\nneedle two\n").unwrap();
    assert_eq!(f.grep(json!({ "pattern": "needle" })).await, "old.txt:1: needle caf\u{fffd}\nold.txt:2: needle two");
}
