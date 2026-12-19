//! Pre-exec shell permission and secret-file checks (#450, #451): runs before
//! spawning any foreground or background shell command. On a machine that
//! can't sandbox commands, `[sandbox] fallback` is settled here first (ADR 0087).

use crate::config::SandboxFallback;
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
    no_sandbox(ctx, &mut policy).await?;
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
    // Past the stop, the guard lets a command naming outside paths through
    // only when the user already approved them all, so it is asked about.
    if !named.ask.is_empty() {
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

/// Settle a fallback in force: refuse, or ask before running this command
/// unconfined. `Off` already turned the policy off. Every refusal says not to
/// call bash again, since nothing the model does can change the answer.
async fn no_sandbox(ctx: &Ctx, policy: &mut Policy) -> Result<(), ToolError> {
    let why = crate::config::sandbox_missing().unwrap_or("This computer has no sandbox");
    let fix = "The user can set [sandbox] fallback = \"off\" in config.toml to run commands without one.";
    match policy.fallback {
        Some(SandboxFallback::Refuse) => Err(ToolError::sandbox(format!(
            "[sandbox: not run. {why}, so shell commands can't be sandboxed, and [sandbox] fallback = \"refuse\". Don't call bash again this session; use the file tools. {fix}]"
        ))),
        Some(SandboxFallback::Ask) if !policy.off => {
            if ctx.unsandboxed().await {
                policy.off = true;
                Ok(())
            } else if ctx.is_cancelled() {
                Err(ToolError::new("interrupted", "[interrupted before the command ran]"))
            } else {
                Err(ToolError::sandbox(format!(
                    "[sandbox: not run. {why}, so shell commands can't be sandboxed, and running them without one was not allowed. Don't call bash again this session; use the file tools. {fix}]"
                )))
            }
        }
        _ => Ok(()),
    }
}
