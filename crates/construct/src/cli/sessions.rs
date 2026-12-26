//! `construct sessions {export,show,fork}`: reading and branching a
//! project's journal. Forking by reference (ADR 0067) prints only the new
//! session id, ready for `construct --resume <id>` or `construct run -c`.

use anyhow::{Result, bail};
use clap::Subcommand;
use construct_core::config::{Config, Paths};
use construct_core::{journal, manifest, tools};
use std::io::Write as _;

#[derive(Subcommand)]
pub(super) enum SessionsCmd {
    /// Print a session as JSONL in the old `sessions/<id>.jsonl` shape.
    Export { id: String },
    /// Print a session as a readable transcript, found in any project's journal.
    Show { id: String },
    /// Fork a session by reference at `--seq` (default: its latest seq) and print the new session id.
    Fork {
        /// Parent session id in this project's journal.
        id: String,
        /// Inclusive parent row seq to branch from (default: parent's last seq).
        #[arg(long)]
        seq: Option<i64>,
    },
}

pub(super) fn run(cfg: &Config, paths: &Paths, cmd: SessionsCmd, sources: &tools::ToolSources) -> Result<()> {
    match cmd {
        SessionsCmd::Export { id } => {
            let db = journal::Journal::open(&journal::path(paths, &std::env::current_dir()?))?;
            let entries = db.since(&id, 0)?;
            if entries.is_empty() {
                bail!("no session {id} in this project's journal");
            }
            let mut out = std::io::stdout().lock();
            for line in journal::export(&entries, tools::ENABLE_TOOLS) {
                writeln!(out, "{line}")?;
            }
            Ok(())
        }
        SessionsCmd::Show { id } => {
            let (_, entries) = journal::find(paths, &id)?;
            print!("{}", journal::transcript(&entries));
            Ok(())
        }
        SessionsCmd::Fork { id, seq } => {
            let cwd = std::env::current_dir()?;
            let file = journal::path(paths, &cwd);
            let catalog = tools::Catalog::build_extended(&cfg.tools, None, &tools::Deck::default(), sources)?;
            let manifest = manifest::Manifest::new(cfg, catalog.names());
            let (writer, _) = journal::Writer::fork(&file, &id, seq, &cwd, cfg.model.clone(), manifest)?;
            println!("{}", writer.session);
            Ok(())
        }
    }
}
