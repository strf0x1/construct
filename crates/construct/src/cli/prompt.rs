//! `construct prompt`: the system prompt a session here starts with, drawn in
//! labelled sections. Reading only: no key, no request, no journal row.

use anyhow::{Result, bail};
use clap::Args;
use construct_core::agent;
use construct_core::config::{Config, Paths};
use construct_core::event::Event;
use construct_core::journal;
use construct_core::prompt::Prompt;
use construct_core::tools::ToolSources;
use std::io::{ErrorKind, IsTerminal, Write};

#[derive(Args)]
pub(super) struct PromptArgs {
    /// Print only the exact text the model gets.
    #[arg(long, conflicts_with_all = ["tools", "diff"])]
    raw: bool,
    /// Also list the tool definitions sent beside the prompt.
    #[arg(long, conflicts_with = "session")]
    tools: bool,
    /// Show the prompt a past session recorded when it began.
    #[arg(long, value_name = "ID")]
    session: Option<String>,
    /// With --session: what changed between that prompt and the one a session here gets now.
    #[arg(long, requires = "session")]
    diff: bool,
}

pub(super) fn run(cfg: &Config, paths: &Paths, args: &PromptArgs, sources: &ToolSources) -> Result<()> {
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let past = args.session.as_deref().map(|id| recorded(paths, id)).transpose()?;
    let now = || agent::preview(cfg, paths, &std::env::current_dir()?, sources);
    let text = match past {
        Some(past) if args.diff => changes(&past, &now()?.prompt.text(), color),
        Some(past) if args.raw => past,
        Some(past) => construct_tui::print_prompt(&Prompt::recorded(&past), &[], color),
        None => {
            let now = now()?;
            if args.raw {
                now.prompt.text()
            } else {
                let tools = if args.tools { now.tools.as_slice() } else { &[] };
                construct_tui::print_prompt(&now.prompt, tools, color)
            }
        }
    };
    if args.tools && !cfg.mcp.is_empty() {
        let names: Vec<&str> = cfg.mcp.keys().map(String::as_str).collect();
        eprintln!("not listed: tools of the MCP servers a session starts ({})", names.join(", "));
    }
    // `construct prompt | head` closes the pipe early; that is not a failure.
    match std::io::stdout().write_all(text.as_bytes()) {
        Err(e) if e.kind() == ErrorKind::BrokenPipe => Ok(()),
        r => Ok(r?),
    }
}

fn recorded(paths: &Paths, id: &str) -> Result<String> {
    let (_, entries) = journal::find(paths, id)?;
    let found = entries.iter().find_map(|e| match &e.event {
        Event::System { message } => message.content.clone(),
        _ => None,
    });
    let Some(text) = found else { bail!("session {id} recorded no system prompt") };
    Ok(text)
}

fn changes(past: &str, now: &str, color: bool) -> String {
    let diff = construct_core::prompt::diff(past, now);
    if diff.is_empty() {
        return "no change since that session began\n".into();
    }
    if !color {
        return diff;
    }
    diff.lines()
        .map(|l| match l.chars().next() {
            Some('+') => format!("\x1b[32m{l}\x1b[0m\n"),
            Some('-') => format!("\x1b[31m{l}\x1b[0m\n"),
            Some('@') => format!("\x1b[36m{l}\x1b[0m\n"),
            _ => format!("{l}\n"),
        })
        .collect()
}
