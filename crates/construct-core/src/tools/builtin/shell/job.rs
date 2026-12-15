//! Starting a shell command as a background job: the call returns a handle at
//! once, and the registry (`jobs`) owns the command from there. The command
//! runs under the same sandbox policy the foreground call would, with the
//! permission questions already settled at spawn by `shell::run` and a
//! non-interactive GitHub broker handle (#496).

use super::{Shell, github_env};
use crate::jobs::{self, Kind};
use crate::sandbox::Policy;
use crate::tools::{Call, Ctx, ToolError};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;
use tokio::sync::watch;

/// The handle a started job gives back.
pub(super) struct Started {
    pub id: String,
    pub text: String,
}

pub(super) fn start(
    ctx: &Ctx,
    shell: &Shell,
    call: &Call,
    command: &str,
    cwd: &Path,
    policy: &Policy,
    asked: Option<&Value>,
) -> Result<Started, ToolError> {
    let Some(sink) = call.sink() else {
        return Err(ToolError::new("no_session", "background jobs need a session to report to"));
    };
    // The call can ask for less than the limit, never more.
    let max_secs = shell.background_timeout;
    let secs = asked.and_then(Value::as_u64).map_or(max_secs, |s| s.clamp(1, max_secs));
    let gh = github_env::prepare(ctx, policy, cwd, watch::channel(false).1, false)?;
    let inner = jobs::command_body_with_env(gh.policy, command.to_string(), cwd.to_path_buf(), gh.env);
    let (broker, git, sudo) = (gh._broker, gh._git, gh._sudo);
    let body: jobs::Body = Box::new(move |run| {
        Box::pin(async move {
            let (_keep_broker, _keep_git, _keep_sudo) = (broker, git, sudo);
            inner(run).await
        })
    });
    let id = shell
        .jobs
        .start(jobs::Spec {
            kind: Kind::Shell,
            label: command.to_string(),
            call_id: call.id.clone(),
            timeout: Duration::from_secs(secs),
            sink: (sink.0, sink.1),
            body,
        })
        .map_err(|e| ToolError::new("job_limit", e))?;
    let text = format!(
        "started job {id} in the background (time limit {secs}s). You will be told when it ends (completed, failed or timed out), with the end of its output, so don't poll it. The job tool reads it sooner or cancels it."
    );
    Ok(Started { id, text })
}
