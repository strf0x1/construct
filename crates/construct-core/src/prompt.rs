//! The system prompt. Kept short on purpose: no tool essays. Two things are
//! stated up front. The sandbox's limits, from the config in force, so the
//! model works within them instead of finding them one failed call at a time.
//! And the skill index, one line per skill, because nothing else puts a skill
//! in front of the model (there is no per-turn router, ADR 0081). The prompt is
//! built once per session, so the index does not move the cached prefix. It is
//! built as labelled sections (`parts`), which people read with
//! `construct prompt`; the model gets their concatenation.

mod parts;
mod project;

pub use parts::{Kind, LeftOut, Prompt, Section, diff};

use crate::config::{SandboxConfig, SandboxFallback};
use crate::memory;
use std::path::Path;

const BASE: &str = "You are construct, a coding agent working in the user's terminal. Use your tools to do what the user asks, then stop.

- Read before you edit. Make the smallest change that does the job and match the surrounding code.
- Use read/grep/glob/edit/write for reading, searching, and modifying files — do not use {shell} (cat, sed, rg, find, heredocs, python) when a dedicated file tool applies. Reserve {shell} for builds, tests, git, and commands without a dedicated tool. Run independent tool calls in parallel.
- After code changes, run the repository's own test/check command (check project instructions, Cargo/xtask, Makefile, etc.) and fix any failures before stopping.
- Be brief. Use GitHub markdown. Refer to code as path:line.
- Don't narrate before tool calls. When done, say what changed and how you verified it in a few sentences.
{skills}{peers}- <system-reminder> blocks come from the harness, not the user.";

/// The wire names of the tools the prompt names; the session's builder
/// (`agent`) owns them, so `prompt` does not depend on `tools`. The skill
/// tools are `None` in a build without them (#271), and the lines that
/// would name them are left out.
#[derive(Clone, Copy)]
pub struct ToolNames {
    pub shell: &'static str,
    pub grep: &'static str,
    pub skill_view: Option<&'static str>,
    pub skill_manage: Option<&'static str>,
    pub peer: Option<&'static str>,
    /// The file editor, which changes construct's own settings (#555).
    pub edit: Option<&'static str>,
}

/// The rule that keeps skill files away from file tools, when both skill
/// tools exist to send the model to instead.
fn skills_rule(names: ToolNames) -> String {
    match (names.skill_view, names.skill_manage) {
        (Some(v), Some(m)) => format!(
            "- The skill library is outside the workspace; read and change skills only with the {v} and {m} tools, never file tools or {}.\n",
            names.shell
        ),
        _ => String::new(),
    }
}

/// Tell the model about connected peers only when this home has a hub.
fn peers_rule(names: ToolNames) -> String {
    match names.peer {
        Some(p) => format!("- Other machines joined to this host's hub are reachable as peers via the {p} tool.\n"),
        None => String::new(),
    }
}

/// The fixed part of the prompt, naming the shell tool through its constant
/// and the content-search tool as it is called.
fn base(names: ToolNames, search: Option<&str>) -> String {
    let base = BASE
        .replace("{skills}", &skills_rule(names))
        .replace("{peers}", &peers_rule(names))
        .replace("{shell}", names.shell);
    let named = format!("/{}/", names.grep);
    match search {
        Some(n) if n == names.grep => base,
        Some(n) => base.replace(&named, &format!("/{n}/")),
        None => base.replace(&named, "/"),
    }
}

/// `strategy` is `[learn] strategy`: a learner that keeps its own store
/// (`learn::prompt_block`) adds it here. `search` is what the content-search
/// tool is called this session (`ToolsConfig::search_tool`), or `None` when
/// it does not exist: the prompt never names a tool the model does not have.
/// `git` is the `gitstate` line, computed by the caller (it runs a process,
/// so it starts early and overlaps session setup). `config` is construct's
/// global `config.toml` and `project_config` is this project's file; the
/// model changes them with the edit tool (#555, #583).
#[expect(
    clippy::too_many_arguments,
    reason = "prompt assembly takes the session's environment, stores, tool names, sandbox, optional peer id and git state"
)]
pub fn build(
    cwd: &Path,
    memory: &memory::Store,
    skills: &crate::skills::Stack,
    strategy: &str,
    names: ToolNames,
    search: Option<&str>,
    sandbox: &SandboxConfig,
    config: &Path,
    project_config: &Path,
    peer_id: Option<&str>,
    git: Option<&str>,
) -> Prompt {
    build_with_specs(
        cwd,
        memory,
        skills,
        strategy,
        names,
        search,
        sandbox,
        config,
        project_config,
        peer_id,
        git,
        crate::sysinfo::cached(),
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "prompt assembly takes the session's environment, stores, tool names, sandbox, optional peer id, git state and host specs"
)]
fn build_with_specs(
    cwd: &Path,
    memory: &memory::Store,
    skills: &crate::skills::Stack,
    strategy: &str,
    names: ToolNames,
    search: Option<&str>,
    sandbox: &SandboxConfig,
    config: &Path,
    project_config: &Path,
    peer_id: Option<&str>,
    git: Option<&str>,
    specs: &crate::sysinfo::Specs,
) -> Prompt {
    let mut p = Prompt::default();
    p.add(Kind::Rules, parts::RULES, base(names, search) + "\n", "");
    if names.peer.is_none() {
        p.left_out.push(LeftOut { name: "Peers rule", why: "this home has no hub".into() });
    }
    p.add(Kind::Live, parts::ENVIRONMENT, environment(cwd, peer_id, git, specs), "");
    let mut limits = sandbox_block(sandbox, sandbox.fallback_in_force());
    if let Some(edit) = names.edit {
        limits.push_str(&format!(
            "- Your settings are in {} (global) and {} (this project, wins over global); change them with {edit}. Changes that widen access ask the user.\n",
            config.display(),
            project_config.display()
        ));
    }
    p.add(Kind::Live, parts::SANDBOX, limits, "");
    project::add(&mut p, cwd);
    p.add(Kind::Learned, parts::MEMORY, memory.prompt_block(), "nothing remembered yet");
    p.add(Kind::Learned, parts::LESSONS, crate::learn::prompt_block(strategy, memory), "nothing learned here yet");
    match names.skill_view {
        Some(view) => {
            p.add(Kind::Skills, parts::KIT_SKILLS, kit_index(skills, view), "this project has no skills of its own");
            p.add(Kind::Skills, parts::SKILLS, skill_index(skills, view), "no skills in the library");
        }
        None => p.left_out.push(LeftOut { name: parts::SKILLS, why: "this build has no skill tools".into() }),
    }
    p
}

fn environment(cwd: &Path, peer_id: Option<&str>, git: Option<&str>, specs: &crate::sysinfo::Specs) -> String {
    let mut s = String::from("\n# Environment\n");
    if let Some(id) = peer_id {
        s.push_str(&format!("- peer: {id} (remote construct connected to a hub)\n"));
    }
    s.push_str(&format!("- cwd: {}\n", cwd.display()));
    s.push_str(&format!("- os: {}\n", specs.os_line()));
    if let Some(hw) = specs.hardware_line() {
        s.push_str(&format!("- hardware: {hw}\n"));
    }
    // The state line (`gitstate`) says more than "is a repo"; the bare marker
    // stays for when git could not be asked.
    match git {
        Some(line) => s.push_str(&format!("- {line}\n")),
        None if cwd.join(".git").exists() => s.push_str("- git repo: yes\n"),
        None => {}
    }
    s.push_str(&format!("- date: {}\n", today()));
    s
}

/// The project kit's own skills, one line each. Empty with none.
fn kit_index(skills: &crate::skills::Stack, view: &str) -> String {
    let Some(kit) = skills.kit() else { return String::new() };
    let list = kit.list();
    if list.is_empty() {
        return String::new();
    }
    let mut s = format!("\n# Skills for this project ({}) — load with the {view} tool when one applies\n", kit.name());
    for k in list {
        s.push_str(&format!("- {}: {}\n", k.name, crate::text::truncate(&k.description, 200)));
    }
    s
}

/// Every reachable skill a project kit doesn't already list above, one line
/// each: name and description, which is all the model sees of a skill until
/// it loads one. Empty with no skills.
fn skill_index(skills: &crate::skills::Stack, view: &str) -> String {
    let kit: Vec<String> = skills.kit().map(|k| k.list().into_iter().map(|s| s.name).collect()).unwrap_or_default();
    let rest: Vec<_> = skills.all().into_iter().filter(|s| !kit.contains(&s.name)).collect();
    if rest.is_empty() {
        return String::new();
    }
    let mut s = format!("\n# Skills — load with the {view} tool when one applies\n");
    for k in rest {
        s.push_str(&format!("- {}: {}\n", k.name, crate::text::truncate(&k.description, 200)));
    }
    s
}

/// What the tools can and cannot reach, as the model needs to know it. It
/// mirrors `sandbox::Policy::new`: the network is blocked only where the
/// sandbox is enforced and `[sandbox] network` is "off".
/// The sandbox as the model will meet it: `fallback` is what this machine
/// falls back to when it can't enforce `cfg.mode` (ADR 0087).
fn sandbox_block(cfg: &SandboxConfig, fallback: Option<SandboxFallback>) -> String {
    let secrets = match cfg.allow_env.as_slice() {
        [] => "- Credentials and secrets are removed from the tools' environment.\n".to_string(),
        names => format!(
            "- Credentials and secrets are removed from the tools' environment, except these the user allows in shell commands: {}\n",
            names.join(", ")
        ),
    };
    let network = "- The network is not blocked by construct, but the machine may be offline. If a fetch fails, don't retry it; work from what is on disk.\n";
    if fallback == Some(SandboxFallback::Off) {
        return format!(
            "\n# Sandbox\n- None: this computer can't sandbox commands, so tools run with the user's own permissions.\n{secrets}{network}"
        );
    }
    if cfg.mode == "off" {
        return format!("\n# Sandbox\n- None: tools run with the user's own permissions.\n{secrets}{network}");
    }
    let mut s = String::from("\n# Sandbox\nTools run in a sandbox; work within it rather than around it.\n");
    if cfg.mode == "read-only" {
        s.push_str("- Read-only: the working directory, system paths and installed toolchains.\n");
        s.push_str("- Writable: only $TMPDIR, for scratch files (/tmp is not writable).\n");
    } else {
        s.push_str("- Read and write: the working directory, and $TMPDIR for scratch files (/tmp is not writable).\n");
        s.push_str("- Read-only: system paths and installed toolchains.\n");
    }
    if !cfg.allow_read.is_empty() {
        s.push_str(&format!("- Also readable: {}\n", cfg.allow_read.join(", ")));
    }
    if !cfg.allow_write.is_empty() {
        s.push_str(&format!("- Also writable: {}\n", cfg.allow_write.join(", ")));
    }
    s.push_str("- Everything else on disk is hidden, so a search outside these finds nothing. Search the workspace; if something isn't there, ask the user where it is.\n");
    s.push_str(
        "- A call that goes past these limits asks the user when someone can answer, and is denied otherwise.\n",
    );
    s.push_str(match fallback {
        Some(SandboxFallback::Ask) => "- This computer can't sandbox shell commands. The first bash call asks the user whether to run them without one; if the answer is no, bash won't run this session.\n",
        Some(SandboxFallback::Refuse) => "- This computer can't sandbox shell commands, so bash won't run. Use the file tools.\n",
        _ => "",
    });
    s.push_str(&secrets);
    // Asked to run without a sandbox, bash runs without its network block too.
    s.push_str(if cfg.no_network() && fallback.is_none() {
        "- The network is blocked for bash ([sandbox] network = \"off\"), so fetches, installs and pushes there fail, often as a DNS error. Don't retry them; work from what is on disk, or ask the user to run the command.\n"
    } else {
        network
    });
    s
}

fn today() -> String {
    let secs = (crate::journal::now_ms() / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

/// The user message for `/<skill> text`: the skill the user picked, then
/// what they asked. With no `text` the skill itself is the request.
pub fn invoked_skill(name: &str, body: &str, text: &str) -> String {
    let ask = if text.trim().is_empty() {
        "The user gave no further request; follow the skill, and ask what they want if it needs input.".to_string()
    } else {
        text.to_string()
    };
    format!("<skill name=\"{name}\" invoked-by=\"user\">\n{}\n</skill>\n\n{ask}", body.trim_end())
}

/// `None` too in a build with no skill tool (`view`) to load one with.
#[cfg(test)]
mod tests {
    const NAMES: ToolNames = ToolNames {
        shell: Shell::NAME,
        grep: Grep::NAME,
        skill_view: Some(crate::skills::VIEW_TOOL),
        skill_manage: Some(crate::skills::MANAGE_TOOL),
        peer: None,
        edit: Some(crate::tools::edit::Edit::NAME),
    };
    use super::*;
    use crate::tools::{grep::Grep, shell::Shell};

    fn sandbox(mode: &str) -> SandboxConfig {
        SandboxConfig { mode: mode.into(), ..SandboxConfig::default() }
    }

    #[test]
    fn the_sandbox_block_states_the_limits_in_force() {
        let ws = sandbox_block(&sandbox("workspace"), None);
        assert!(ws.contains("Read and write: the working directory"), "{ws}");
        assert!(ws.contains("/tmp is not writable") && ws.contains("may be offline"), "{ws}");
        assert!(!ws.contains("can't sandbox"), "{ws}");
        let ro = sandbox_block(&sandbox("read-only"), None);
        assert!(ro.contains("Writable: only $TMPDIR") && !ro.contains("Read and write"), "{ro}");
        let off = sandbox_block(&sandbox("off"), None);
        assert!(off.contains("None: tools run with the user's own permissions") && !off.contains("hidden"), "{off}");
        let extra = SandboxConfig { allow_read: vec!["~/notes".into()], ..sandbox("workspace") };
        assert!(sandbox_block(&extra, None).contains("Also readable: ~/notes"));
        let env = SandboxConfig { allow_env: vec!["NPM_TOKEN".into()], ..sandbox("workspace") };
        assert!(sandbox_block(&env, None).contains("the user allows in shell commands: NPM_TOKEN\n"));
    }

    #[test]
    fn the_network_line_follows_the_setting_wherever_the_sandbox_is_enforced() {
        let off = |mode: &str| SandboxConfig { network: "off".into(), ..sandbox(mode) };
        for mode in ["workspace", "read-only"] {
            let s = sandbox_block(&off(mode), None);
            assert!(s.contains("The network is blocked for bash") && !s.contains("not blocked"), "{s}");
        }
        // No sandbox, no block: the setting has nothing to enforce it.
        for s in [
            sandbox_block(&off("off"), None),
            sandbox_block(&off("workspace"), Some(SandboxFallback::Off)),
            sandbox_block(&off("workspace"), Some(SandboxFallback::Ask)),
        ] {
            assert!(s.contains("The network is not blocked"), "{s}");
        }
    }

    #[test]
    fn a_machine_without_a_sandbox_is_named_in_the_block() {
        let off = sandbox_block(&sandbox("workspace"), Some(SandboxFallback::Off));
        assert!(off.contains("None: this computer can't sandbox commands") && !off.contains("hidden"), "{off}");
        let ask = sandbox_block(&sandbox("workspace"), Some(SandboxFallback::Ask));
        assert!(ask.contains("Read and write: the working directory") && ask.contains("first bash call asks"), "{ask}");
        let refuse = sandbox_block(&sandbox("workspace"), Some(SandboxFallback::Refuse));
        assert!(refuse.contains("bash won't run. Use the file tools"), "{refuse}");
    }

    fn tools_line(search: Option<&str>) -> String {
        base(NAMES, search)
            .lines()
            .find(|l| l.contains(&format!("Reserve {} for builds", Shell::NAME)))
            .unwrap()
            .to_string()
    }

    #[test]
    fn the_prompt_names_the_search_tool_as_it_is_called() {
        // The golden request snapshots pin the whole default prompt.
        assert!(!base(NAMES, Some("grep")).contains("{shell}") && !base(NAMES, Some("grep")).contains("{skills}"));
        assert!(tools_line(Some("grep")).contains("read/grep/glob/edit"));
        assert!(tools_line(Some("search")).contains("read/search/glob/edit"));
        // No search tool: the prompt must not offer one.
        assert!(tools_line(None).contains("read/glob/edit") && !tools_line(None).contains("grep"));
    }

    #[test]
    fn the_prompt_names_skill_tools_only_when_the_build_has_them() {
        let rule = "read and change skills only with the skill and skill_manage tools, never file tools or bash.";
        assert!(base(NAMES, Some("grep")).contains(rule));
        let bare = ToolNames { skill_view: None, skill_manage: None, ..NAMES };
        assert!(!base(bare, Some("grep")).contains("skill"), "{}", base(bare, Some("grep")));
    }

    #[test]
    fn truncated_project_instructions_say_how_much_was_omitted_and_where_to_read_more() {
        let short = project::instructions("AGENTS.md", "short guide\n");
        assert!(!short.contains("truncated"), "{short}");

        let long: String = (1..=300).map(|i| format!("line {i:03}: project instructions content here\n")).collect();
        let shown = project::instructions("AGENTS.md", &long);
        assert!(shown.contains("[… AGENTS.md truncated: showing "), "{shown}");
        assert!(shown.contains("of 300 lines"), "{shown}");
        assert!(shown.contains("use read on AGENTS.md with offset="), "{shown}");
    }

    #[test]
    fn the_prompt_mentions_peers_only_when_the_hub_offers_the_peer_tool() {
        assert!(!base(NAMES, Some("grep")).contains("peers"));
        let with_peers = ToolNames { peer: Some("peer"), ..NAMES };
        let p = base(with_peers, Some("grep"));
        assert!(p.contains("reachable as peers via the peer tool"), "{p}");
    }

    #[test]
    fn a_peer_session_names_its_peer_id_in_the_environment() {
        let dir = std::env::temp_dir().join(format!("construct-prompt-peer-{}", std::process::id()));
        let paths = crate::config::Paths { home: dir.clone() };
        let mem = memory::Store::new(&paths, &crate::config::MemoryConfig::default());
        let skills = crate::skills::Stack::new(&paths, None);
        let project = crate::config::project_config(&paths, &dir);
        let local = build(
            &dir,
            &mem,
            &skills,
            "hybrid",
            NAMES,
            Some("grep"),
            &sandbox("workspace"),
            &dir,
            &project,
            None,
            None,
        )
        .text();
        assert!(!local.contains("- peer:"));
        let remote = build(
            &dir,
            &mem,
            &skills,
            "hybrid",
            NAMES,
            Some("grep"),
            &sandbox("workspace"),
            &dir,
            &project,
            Some("brandons-m4"),
            None,
        )
        .text();
        assert!(remote.contains("- peer: brandons-m4 (remote construct connected to a hub)"), "{remote}");
        let settings = format!(
            "- Your settings are in {} (global) and {} (this project, wins over global); change them with edit.",
            dir.display(),
            project.display()
        );
        assert!(local.contains(&settings), "{local}");
        let bare = build(
            &dir,
            &mem,
            &skills,
            "hybrid",
            ToolNames { edit: None, ..NAMES },
            None,
            &sandbox("off"),
            &dir,
            &project,
            None,
            None,
        )
        .text();
        assert!(!bare.contains("Your settings"), "a build without edit doesn't name it");
    }

    #[test]
    fn the_git_state_line_sits_in_the_environment_and_replaces_the_bare_marker() {
        let dir = std::env::temp_dir().join(format!("construct-prompt-git-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let paths = crate::config::Paths { home: dir.clone() };
        let mem = memory::Store::new(&paths, &crate::config::MemoryConfig::default());
        let skills = crate::skills::Stack::new(&paths, None);
        let project = crate::config::project_config(&paths, &dir);
        let p = |git| {
            build(&dir, &mem, &skills, "hybrid", NAMES, Some("grep"), &sandbox("workspace"), &dir, &project, None, git)
                .text()
        };
        let with = p(Some("git: main, no upstream, clean"));
        assert!(with.contains("\n- git: main, no upstream, clean\n") && !with.contains("git repo: yes"), "{with}");
        // Git could not be asked, but the directory is a repo.
        assert!(p(None).contains("- git repo: yes"));
    }

    #[test]
    fn the_environment_includes_os_and_hardware_specs_when_present() {
        let dir = std::env::temp_dir().join(format!("construct-prompt-specs-{}", std::process::id()));
        let paths = crate::config::Paths { home: dir.clone() };
        let mem = memory::Store::new(&paths, &crate::config::MemoryConfig::default());
        let skills = crate::skills::Stack::new(&paths, None);
        let project = crate::config::project_config(&paths, &dir);
        let specs = crate::sysinfo::Specs {
            os: Some("Omarchy 4.6.1".into()),
            machine: Some("ASUS PRIME Z790-A WIFI".into()),
            memory_bytes: Some(128 << 30),
            gpus: vec!["NVIDIA GeForce RTX 4090 (24 GiB)".into()],
        };
        let full = build_with_specs(
            &dir,
            &mem,
            &skills,
            "hybrid",
            NAMES,
            Some("grep"),
            &sandbox("workspace"),
            &dir,
            &project,
            None,
            None,
            &specs,
        )
        .text();
        assert!(full.contains("- os: Omarchy 4.6.1 ("), "{full}");
        assert!(
            full.contains("- hardware: ASUS PRIME Z790-A WIFI, 128 GiB RAM, GPU: NVIDIA GeForce RTX 4090 (24 GiB)\n"),
            "{full}"
        );
        let empty = build_with_specs(
            &dir,
            &mem,
            &skills,
            "hybrid",
            NAMES,
            Some("grep"),
            &sandbox("workspace"),
            &dir,
            &project,
            None,
            None,
            &crate::sysinfo::Specs::default(),
        )
        .text();
        assert!(empty.contains(&format!("- os: {} {}\n", std::env::consts::OS, std::env::consts::ARCH)), "{empty}");
        assert!(!empty.contains("- hardware:"), "{empty}");
    }

    #[test]
    fn recorded_text_cuts_back_into_the_sections_it_was_built_from() {
        let mut built = Prompt::default();
        let long = format!("intro\n# Sandbox\nthe file's own heading\n{}", "filler line\n".repeat(900));
        built.add(Kind::Rules, parts::RULES, base(NAMES, Some("grep")) + "\n", "");
        built.add(
            Kind::Live,
            parts::ENVIRONMENT,
            environment(Path::new("/w"), None, None, &crate::sysinfo::Specs::default()),
            "",
        );
        built.add(Kind::Live, parts::SANDBOX, sandbox_block(&sandbox("workspace"), None), "");
        built.add(Kind::Project, parts::PROJECT, project::instructions("AGENTS.md", &long), "");
        let dir = std::env::temp_dir().join(format!("construct-prompt-recorded-{}", std::process::id()));
        let paths = crate::config::Paths { home: dir.clone() };
        let mem = memory::Store::new(&paths, &crate::config::MemoryConfig::default());
        let note = |t: &str| memory::Op { action: "add".into(), content: Some(t.into()), old_text: None };
        mem.apply(memory::Target::User, &[note("likes short answers")]).unwrap();
        mem.apply(memory::Target::Memory, &[note("has two disks")]).unwrap();
        built.add(Kind::Learned, parts::MEMORY, mem.prompt_block(), "");
        let back = Prompt::recorded(&built.text());
        assert_eq!(back.sections, built.sections);
        assert_eq!(back.text(), built.text());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_cut_project_file_and_absent_parts_are_named() {
        let dir = std::env::temp_dir().join(format!("construct-prompt-notes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut none = Prompt::default();
        project::add(&mut none, &dir);
        assert_eq!(none.left_out[0].why, "no AGENTS.md or CLAUDE.md here");
        std::fs::write(dir.join("CLAUDE.md"), "line of nineteen ch\n".repeat(1000)).unwrap();
        let mut cut = Prompt::default();
        project::add(&mut cut, &dir);
        let note = cut.sections[0].note.clone().unwrap();
        assert_eq!(note, "CLAUDE.md is cut: the model sees 400 of 1000 lines (8000 of 19999 bytes)");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
