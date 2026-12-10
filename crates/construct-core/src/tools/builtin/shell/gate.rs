//! Pre-exec shell permission and secret-file checks (#450, #451): runs before
//! spawning any foreground or background shell command.

use crate::permission::{Access, Outside, outside};
use crate::sandbox::Policy;
use crate::tools::{Ctx, ToolError};
use serde_json::json;
use std::path::{Path, PathBuf};

/// Settled pre-exec state handed back to `shell::run`.
pub(super) struct Checked {
    pub(super) policy: Policy,
    pub(super) named: Outside,
    pub(super) stopped: bool,
    pub(super) declined: Vec<PathBuf>,
}

pub(super) async fn check(ctx: &Ctx, command: &str, cwd: &Path) -> Result<Checked, ToolError> {
    let mut policy = ctx.policy();
    let named = outside(&policy, command, cwd);
    if !named.secret.is_empty() {
        let places: Vec<String> = named.secret.iter().map(|p| p.display().to_string()).collect();
        let verb = if places.len() == 1 { "is" } else { "are" };
        return Err(ToolError::sandbox(format!(
            "[sandbox: not run. {} {verb} blocked as a secret file. Use read on .env files to inspect variable names without values, or configure [sandbox] deny_read in config.toml.]",
            places.join(", ")
        ))
        .with_data(json!({ "sandbox": { "secret": places, "refused": true } })));
    }
    ctx.check_shell_command(command, cwd).await?;
    let stopped = ctx.shell_guard(&named)?;
    let mut declined = vec![];
    if !named.ask.is_empty() && !stopped {
        let split = ctx.partition_shell_reads(named.ask.clone());
        if !split.denied.is_empty() {
            let places: Vec<String> = split.denied.iter().map(|(p, r)| format!("{} ({r})", p.display())).collect();
            return Err(ToolError::new(
                "permissions",
                format!("[permissions: not run. Denied by [permissions] rule: {}.]", places.join(", ")),
            ));
        }
        if !split.auto_allowed.is_empty() {
            policy = policy.widened(&split.auto_allowed, &[]);
        }
        if !split.ask.is_empty() {
            match ctx.ask_shell(command, Access::Read, split.ask.clone(), true).await {
                Some(extra) => policy = policy.widened(&extra, &[]),
                None => declined = split.ask,
            }
            if ctx.is_cancelled() {
                return Err(ToolError::new("interrupted", "[interrupted before the command ran]"));
            }
        }
    }
    Ok(Checked { policy, named, stopped, declined })
}
