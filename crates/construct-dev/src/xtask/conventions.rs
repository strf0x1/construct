//! Repo conventions the toolchain cannot express: ADR numbering, module
//! docs, test registration, and the one TUI-script runner and env applier in
//! e2e tests. Both ADR and module-doc checks were added after merges broke
//! them; the e2e checks keep local copies of `common::play*` and `Env::apply`
//! from returning.

use std::path::Path;

pub(super) fn problems(root: &Path) -> Vec<String> {
    let mut bad = Vec::new();

    let mut numbers: Vec<u32> = std::fs::read_dir(root.join("docs/adr"))
        .map(|d| {
            d.flatten()
                .filter_map(|e| {
                    let name = e.file_name();
                    name.to_str()?.split('-').next()?.parse().ok()
                })
                .collect()
        })
        .unwrap_or_default();
    numbers.sort_unstable();
    for n in numbers.windows(2).filter(|w| w[0] == w[1]).map(|w| w[0]) {
        bad.push(format!("docs/adr: two ADRs are numbered {n:04}"));
    }
    if let Some((i, n)) = numbers.iter().enumerate().find(|(i, n)| **n as usize != i + 1) {
        bad.push(format!("docs/adr: expected {:04} where {n:04} is (ADR {} of {})", i + 1, i + 1, numbers.len()));
    }

    // `autotests = false`: a test file nobody lists in `tests/it.rs` never runs.
    for it in
        std::fs::read_dir(root.join("crates")).into_iter().flatten().flatten().map(|c| c.path().join("tests/it.rs"))
    {
        let (Some(dir), Ok(listed)) = (it.parent(), std::fs::read_to_string(&it)) else { continue };
        let mut files: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
        files.sort();
        for f in files.iter().filter(|f| f.extension().is_some_and(|x| x == "rs")) {
            let stem = f.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
            if stem != "it" && !listed.contains(&format!("mod {stem};")) {
                let rel = f.strip_prefix(root).unwrap_or(f).display();
                bad.push(format!("{rel}: not listed in tests/it.rs, so it would never run"));
            }
        }
    }

    for file in crate::scratch::rust_sources(&root.join("crates")) {
        let opens_with_doc = std::fs::read_to_string(&file).is_ok_and(|s| s.starts_with("//!"));
        if !opens_with_doc {
            bad.push(format!(
                "{}: module does not open with `//!`",
                file.strip_prefix(root).unwrap_or(&file).display()
            ));
        }
    }

    // Every e2e test drives the TUI through `common::play*` and applies the
    // test home's env through `Env::apply`; local copies hide the driver's log
    // on failure or leak the developer's shell environment.
    for file in std::fs::read_dir(root.join("crates/construct-dev/tests"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "rs") && !p.ends_with("common/mod.rs"))
    {
        let Ok(src) = std::fs::read_to_string(&file) else { continue };
        let rel = file.strip_prefix(root).unwrap_or(&file).display();
        if src.contains("run_script") {
            bad.push(format!("{rel}: call common::play*, not drive::run_script"));
        }
        if src.contains(".env() {") {
            bad.push(format!("{rel}: call Env::apply, not a local env() loop"));
        }
    }
    bad
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_e2e_helpers_are_reported_but_common_is_allowed() {
        let root = std::env::temp_dir().join(format!("construct-conventions-{}", std::process::id()));
        let tests = root.join("crates/construct-dev/tests");
        std::fs::create_dir_all(tests.join("common")).unwrap();
        std::fs::write(tests.join("common/mod.rs"), "drive::run_script(d, script, log)\nfor (k, v) in self.env() {\n")
            .unwrap();
        std::fs::write(tests.join("one.rs"), "drive::run_script(d, script, log)\nfor (k, v) in env.env() {\n").unwrap();
        let bad = problems(&root);
        assert_eq!(bad.len(), 2, "{bad:?}");
        assert!(bad.iter().all(|p| p.contains("crates/construct-dev/tests/one.rs")), "{bad:?}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
