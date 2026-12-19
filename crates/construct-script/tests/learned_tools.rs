//! Learner-proposed tool scripts (#186): validated install into a project's
//! kit, loaded into that project's sessions at refresh, and the deterministic
//! consecutive-failure retirement.

use construct_core::config::{ScriptConfig, ToolsConfig};
use construct_core::jobs::Jobs;
use construct_core::tools::{Catalog, Deck, ToolSources, contract::Scratch};
use construct_script::{Limits, ToolScripts};
use std::path::PathBuf;

struct Home {
    root: PathBuf,
}

impl Home {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("cs-learned-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("tools")).unwrap_or_else(|e| panic!("{e}"));
        Self { root }
    }

    fn scripts(&self) -> ToolScripts {
        ToolScripts::new(
            self.root.join("tools"),
            self.root.join("state.sqlite"),
            Limits::default(),
            &ScriptConfig::default(),
        )
    }

    fn kit(&self) -> PathBuf {
        self.root.join("projects").join("demo-0000")
    }
}

fn says(v: &str) -> String {
    format!("export const meta = {{ description: \"says {v}\" }};\nexport function run() {{ return \"{v}\"; }}\n")
}

fn build(sources: &ToolSources, kit: &std::path::Path) -> Catalog {
    let jobs = Jobs::new(&Default::default());
    Catalog::build_session(&ToolsConfig::default(), None, &Deck::default(), &jobs, sources, Some(kit))
        .unwrap_or_else(|e| panic!("{e}"))
}

fn names(c: &Catalog) -> Vec<String> {
    c.names().into_iter().filter(|n| n == "count" || n == "probe").collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_learned_tool_installs_validated_and_joins_only_its_projects_sessions() {
    let home = Home::new("install");
    let sources = ToolSources::default().with(home.scripts());
    let kit = home.kit();
    let err = sources.install_learned_tool(&kit, "bad", "export function run( {", &[]).unwrap_err();
    assert!(!err.is_empty(), "{err}");
    assert!(!kit.join("scripts/learned-tools/bad.js").exists());

    sources.install_learned_tool(&kit, "count", &says("one"), &["read(path)".into()]).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(sources.learned_tool_names(&kit), ["count"]);
    let info = sources.learned_tools(&kit).into_iter().next().unwrap_or_default();
    assert_eq!((info.version, info.signatures, info.calls), (1, vec!["read(path)".to_string()], 0));
    assert!(info.source.contains("says") || info.source.contains("return \"one\""));
    let here = build(&sources, &kit);
    let elsewhere = build(&sources, &home.root.join("projects/other-0000"));
    assert_eq!(names(&here), ["count"]);
    assert_eq!(names(&elsewhere), Vec::<String>::new(), "another project never sees the tool");

    let out =
        Scratch::new("learned-count").call(&here, "count", "{}").await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(out.text, "one");
}

#[tokio::test(flavor = "multi_thread")]
async fn consecutive_failures_archive_a_learned_tool_and_a_success_resets_the_counter() {
    let home = Home::new("fail");
    let sources = ToolSources::default().with(home.scripts());
    let kit = home.kit();
    let src = "export const meta = { description: \"probe\", schema: { type: \"object\", properties: { fail: { type: \"boolean\" } } } };\n\
               export function run(args) { if (args.fail) throw new Error(\"boom\"); return \"ok\"; }\n";
    sources
        .install_learned_tool(&kit, "probe", src, &["read(path) -> write(path,content)".into()])
        .unwrap_or_else(|e| panic!("{e}"));
    let c = build(&sources, &kit);
    let s = Scratch::new("learned-fail");
    let call = |fail: bool| {
        let c = &c;
        let s = &s;
        let args = if fail { r#"{"fail":true}"# } else { r#"{"fail":false}"# };
        async move { s.call(c, "probe", args).await }
    };
    let failed = |r: Result<construct_core::tools::Output, construct_core::tools::ToolError>| match r {
        Ok(_) => None,
        Err(e) => Some(e.code),
    };
    assert_eq!(failed(call(true).await), Some("script_failed"));
    assert_eq!(failed(call(true).await), Some("script_failed"));
    assert_eq!(call(false).await.unwrap_or_else(|e| panic!("{}", e.message)).text, "ok");
    assert_eq!(failed(call(true).await), Some("script_failed"));
    assert_eq!(failed(call(true).await), Some("script_failed"));
    assert!(kit.join("scripts/learned-tools/probe.js").is_file(), "success reset the counter");
    assert_eq!(failed(call(true).await), Some("script_failed"));
    assert!(!kit.join("scripts/learned-tools/probe.js").exists(), "third consecutive failure archived it");
    let archived: Vec<_> = std::fs::read_dir(kit.join("scripts/learned-tools/.archive"))
        .unwrap_or_else(|e| panic!("{e}"))
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert!(archived.iter().any(|n| n.starts_with("probe-") && n.ends_with(".js")), "{archived:?}");
    let stats: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(kit.join("scripts/learned-tools/probe.json")).unwrap_or_default(),
    )
    .unwrap_or_default();
    assert_eq!((stats["retired"].as_bool(), stats["failures"].as_u64()), (Some(true), Some(3)), "{stats}");
    // Reinstalling the same name as a rework bumps the version and keeps the call history.
    sources.install_learned_tool(&kit, "probe", src, &["read(path)".into()]).unwrap_or_else(|e| panic!("{e}"));
    let info = sources.learned_tools(&kit).into_iter().find(|t| t.name == "probe").unwrap_or_default();
    assert_eq!((info.version, info.retired, info.failures, info.calls), (2, false, 0, 6));
    assert_eq!(info.signatures, ["read(path)"]);
}

#[test]
fn an_unused_tool_retires_after_two_passes_and_rejections_are_remembered() {
    let home = Home::new("unused");
    let sources = ToolSources::default().with(home.scripts());
    let kit = home.kit();
    sources
        .install_learned_tool(&kit, "unused", &says("never"), &["bash(command) -> write".into()])
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(sources.prune_learned_tools(&kit).is_empty(), "first pass is probation");
    let retired = sources.prune_learned_tools(&kit);
    assert_eq!(retired.len(), 1);
    assert_eq!((retired[0].name.as_str(), retired[0].retired), ("unused", true));
    assert!(!kit.join("scripts/learned-tools/unused.js").exists());
    assert!(sources.learned_tools(&kit).iter().all(|t| t.retired));

    let decision = construct_core::tools::LearnedDecision { occurrences: 3, sessions: 3 };
    sources.record_learned_rejection(&kit, "bash -> write", &decision).unwrap_or_else(|e| panic!("{e}"));
    let decisions = sources.learned_decisions(&kit);
    let got = decisions.get("bash -> write").unwrap_or_else(|| panic!("{decisions:?}"));
    assert_eq!((got.occurrences, got.sessions), (3, 3));
}
