//! `ToolScripts` as a catalog sees it: scripts become tools in the `scripts`
//! group, every catalog's view picks up an edit at its next refresh, a broken
//! edit keeps the last good version and says so once, a script named like a
//! fixed tool is left out, and a call with no session has no tools to call.
//! A project's approved copies in its kit join a session in that project, and
//! the operator's script of the same name wins.

use construct_core::config::{ScriptConfig, ToolsConfig};
use construct_core::jobs::Jobs;
use construct_core::tools::{Catalog, Deck, Group, ToolSources, contract::Scratch};
use construct_script::{Limits, ToolScripts};
use std::path::PathBuf;

struct Home {
    root: PathBuf,
}

impl Home {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("cs-tools-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("tools")).unwrap_or_else(|e| panic!("{e}"));
        Self { root }
    }

    fn write(&self, name: &str, src: &str) {
        std::fs::write(self.root.join("tools").join(name), src).unwrap_or_else(|e| panic!("{e}"));
    }

    fn scripts(&self) -> ToolScripts {
        ToolScripts::new(
            self.root.join("tools"),
            self.root.join("state.sqlite"),
            Limits::default(),
            &ScriptConfig::default(),
        )
    }
}

fn catalog(scripts: &ToolScripts) -> Catalog {
    let sources = ToolSources::default().with(scripts.clone());
    Catalog::build_extended(&ToolsConfig::default(), None, &Deck::default(), &sources).unwrap_or_else(|e| panic!("{e}"))
}

/// The script tools, without `script`, which proposes them.
fn names(c: &Catalog) -> Vec<String> {
    c.definitions(&[Group::Scripts])
        .iter()
        .map(|d| d["function"]["name"].as_str().unwrap_or("").to_string())
        .filter(|n| n != "script")
        .collect()
}

fn says(v: &str) -> String {
    format!("export const meta = {{ description: \"says {v}\" }};\nexport function run() {{ return \"{v}\"; }}\n")
}

#[test]
fn every_catalog_sees_an_edit_at_its_next_refresh_and_keeps_the_last_good_one() {
    let home = Home::new("views");
    home.write("hello.js", &says("v1"));
    let scripts = home.scripts();
    let (a, b) = (catalog(&scripts), catalog(&scripts));
    assert_eq!((names(&a), names(&b)), (vec!["hello".to_string()], vec!["hello".to_string()]));
    assert!(a.refresh_live().is_empty() && b.refresh_live().is_empty(), "nothing changed, nothing to say");

    home.write("hello.js", &says("v2"));
    home.write("bye.js", &says("bye"));
    assert!(a.refresh_live().is_empty());
    assert_eq!(names(&a), ["bye", "hello"]);
    // `a` reloaded the library; `b` is behind and catches up on its own refresh.
    b.refresh_live();
    assert_eq!(names(&b), ["bye", "hello"]);
    let defs = b.definitions(&[Group::Scripts]);
    let def = defs.iter().find(|d| d["function"]["name"] == "hello").unwrap_or_else(|| panic!("{defs:?}"));
    assert_eq!(def["function"]["description"], "says v2");

    home.write("hello.js", "export function run( {");
    let notes = a.refresh_live();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!((notes[0].class.as_str(), notes[0].kind.as_str()), ("script", "reload_failed"));
    assert!(notes[0].detail.contains("tools/hello.js") && notes[0].detail.contains("keeping the previous version"));
    assert_eq!(names(&a), ["bye", "hello"], "the last good hello stays");
    assert!(a.refresh_live().is_empty(), "the same broken content is reported once");

    std::fs::remove_file(home.root.join("tools").join("bye.js")).unwrap_or_else(|e| panic!("{e}"));
    a.refresh_live();
    assert_eq!(names(&a), ["hello"]);
}

#[test]
fn a_script_needs_a_description_and_a_fixed_tools_name_is_not_taken() {
    let home = Home::new("rules");
    home.write("nodesc.js", "export function run() { return 1; }");
    home.write("read.js", &says("shadow"));
    home.write("ok.js", &says("ok"));
    let c = catalog(&home.scripts());
    assert_eq!(names(&c), ["ok"]);
    let notes = c.refresh_live();
    let kinds: Vec<(&str, &str)> = notes.iter().map(|n| (n.kind.as_str(), n.detail.as_str())).collect();
    assert!(
        kinds.iter().any(|(k, d)| *k == "reload_failed" && d.contains("nodesc.js") && d.contains("meta")),
        "{kinds:?}"
    );
    assert!(kinds.iter().any(|(k, d)| *k == "name_clash" && d.starts_with("read ")), "{kinds:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_with_no_session_has_no_tools_to_call() {
    let home = Home::new("detached");
    home.write(
        "probe.js",
        "export const meta = { description: \"probe\" };\n\
         export async function run(args, ctx) {\n\
           const listed = ctx.tools.list().length;\n\
           try { await ctx.tools.call(\"read\", { path: \"x\" }); return \"called\"; }\n\
           catch (e) { return `listed ${listed}; ${e.message}`; }\n\
         }\n",
    );
    let c = catalog(&home.scripts());
    let out = Scratch::new("probe").call(&c, "probe", "{}").await.unwrap_or_else(|e| panic!("{}", e.message));
    assert!(out.text.starts_with("listed 0; ctx.tools: no tool \"read\""), "{}", out.text);
}

#[test]
fn a_projects_approved_scripts_join_its_sessions_and_the_operators_name_wins() {
    let home = Home::new("project");
    home.write("shared.js", &says("operator"));
    let kit = home.root.join("projects").join("demo-0000");
    let approved = kit.join("scripts").join("tools");
    std::fs::create_dir_all(&approved).unwrap_or_else(|e| panic!("{e}"));
    std::fs::write(approved.join("local.js"), says("local")).unwrap_or_else(|e| panic!("{e}"));
    std::fs::write(approved.join("shared.js"), says("project")).unwrap_or_else(|e| panic!("{e}"));
    let scripts = home.scripts();
    let sources = ToolSources::default().with(scripts.clone());
    let jobs = Jobs::new(&Default::default());
    let build = |kit: Option<&std::path::Path>| {
        Catalog::build_session(&ToolsConfig::default(), None, &Deck::default(), &jobs, &sources, kit)
            .unwrap_or_else(|e| panic!("{e}"))
    };
    let (here, elsewhere) = (build(Some(&kit)), build(None));
    assert_eq!(names(&here), ["shared", "local"]);
    assert_eq!(names(&elsewhere), ["shared"], "another project's approvals are not offered");
    let defs = here.definitions(&[Group::Scripts]);
    let shared = defs.iter().find(|d| d["function"]["name"] == "shared").unwrap_or_else(|| panic!("{defs:?}"));
    assert_eq!(shared["function"]["description"], "says operator");

    // Withdrawing an approval takes the tool away at the next refresh.
    std::fs::remove_file(approved.join("local.js")).unwrap_or_else(|e| panic!("{e}"));
    here.refresh_live();
    assert_eq!(names(&here), ["shared"]);
}
