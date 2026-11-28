//! `construct hub script push|list|remove` (#421): change a running peer's
//! wake scripts from the hub, with no restart.
//!
//! The design choice: these go only through the running hub to a connected
//! peer, which validates a push with its own script loader before writing
//! it; nothing is queued for a peer that is away, and no offline path edits
//! anything, because only the peer can say whether a script loads. Wake
//! scripts only: tool scripts arrive with #417.

use super::{NO_HUB, ask};
use anyhow::{Context, Result, bail};
use construct_hub::Files;
use construct_hub::control::{Request, Response, SCRIPT_MAX, Script, check_script_name as check_name};
use std::path::PathBuf;

/// The one kind of script a push carries today.
const WAKE: &str = "wake";

#[derive(clap::Subcommand)]
pub(super) enum ScriptCmd {
    /// Validate a JS file on the peer and, if it loads, make it a live wake
    /// script named after the file (`gate.js` is `gate`); a script that
    /// fails leaves the previous version running.
    Push {
        id: String,
        file: PathBuf,
        /// What the script is; only `wake` today.
        #[arg(long, default_value = WAKE, value_parser = kind)]
        kind: String,
    },
    /// List a peer's wake scripts and whether each is live.
    List {
        id: String,
        /// Print JSON instead of lines.
        #[arg(long)]
        json: bool,
    },
    /// Delete one of a peer's wake scripts; it stops filtering at once.
    Remove { id: String, name: String },
}

fn kind(s: &str) -> Result<String, String> {
    if s == WAKE {
        Ok(s.to_string())
    } else {
        Err(format!("only `{WAKE}` scripts can be pushed; tool scripts land with #417"))
    }
}

pub(super) async fn run(files: &Files, cmd: ScriptCmd) -> Result<()> {
    match cmd {
        ScriptCmd::Push { id, file, kind: _ } => {
            let name = name_of(&file)?;
            let source = std::fs::read_to_string(&file).with_context(|| format!("read {}", file.display()))?;
            if source.len() > SCRIPT_MAX {
                bail!("{} is {} bytes, over the {SCRIPT_MAX}-byte limit", file.display(), source.len());
            }
            let req = Request::ScriptPush { id: id.clone(), name: name.clone(), source };
            let scripts = answer(files, &req).await?;
            let live = scripts.iter().find(|s| s.name == name).is_some_and(|s| s.live);
            println!("hub: pushed wakes/{name}.js to {id}{}", if live { "; live" } else { "" });
        }
        ScriptCmd::List { id, json } => {
            let scripts = answer(files, &Request::ScriptList { id: id.clone() }).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&scripts)?);
            } else if scripts.is_empty() {
                println!("{id} has no wake scripts");
            }
            for s in scripts.iter().filter(|_| !json) {
                println!("{}", line(s));
            }
        }
        ScriptCmd::Remove { id, name } => {
            check_name(&name).map_err(anyhow::Error::msg)?;
            answer(files, &Request::ScriptRemove { id: id.clone(), name: name.clone() }).await?;
            println!("hub: removed wakes/{name}.js from {id}");
        }
    }
    Ok(())
}

/// The script name a file pushes as: its stem, which must be a plain name.
fn name_of(file: &std::path::Path) -> Result<String> {
    if file.extension().and_then(|e| e.to_str()) != Some("js") {
        bail!("{} is not a .js file", file.display());
    }
    let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    check_name(stem).map_err(anyhow::Error::msg)?;
    Ok(stem.to_string())
}

async fn answer(files: &Files, req: &Request) -> Result<Vec<Script>> {
    match ask(files, req).await? {
        Some(Response { ok: true, scripts, .. }) => Ok(scripts.unwrap_or_default()),
        Some(r) => bail!("hub: {}", r.error.unwrap_or_default()),
        None => bail!(NO_HUB),
    }
}

fn line(s: &Script) -> String {
    match (s.live, &s.error) {
        (true, None) => format!("{}  live", s.name),
        (true, Some(e)) => format!("{}  live (its newest version failed to load: {e})", s.name),
        (false, e) => format!("{}  not loaded: {}", s.name, e.as_deref().unwrap_or("unknown")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_push_is_named_after_a_plain_js_file_stem() {
        assert_eq!(name_of(std::path::Path::new("/tmp/x/gate.js")).unwrap(), "gate");
        for bad in ["gate.ts", "gate", ".hidden.js", "a b.js", "/tmp/x/../.js"] {
            assert!(name_of(std::path::Path::new(bad)).is_err(), "{bad}");
        }
        assert!(kind("wake").is_ok());
        assert!(kind("tool").unwrap_err().contains("#417"));
    }
}
