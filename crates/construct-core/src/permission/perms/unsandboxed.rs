//! Running a shell command without a sandbox on a machine that has none,
//! under `[sandbox] fallback = "ask"` (ADR 0087): one operation question.
//!
//! The design choice a reader must know: a "no", or nobody there to answer,
//! is remembered for the session, so a model that retries bash never puts the
//! question to the user again. A "yes for the session" is the ordinary
//! operation grant: the request never changes, so it matches every later call.

use super::Perms;
use crate::permission::OperationAsk;
use tokio::sync::watch;

/// The operation the question is journaled as.
pub(in crate::permission) const OPERATION: &str = "sandbox.off";

/// What running without a sandbox means, in construct's words; shared with
/// the `config.edit` panel for `[sandbox] mode = "off"` (#581).
pub(crate) const OWN_PERMISSIONS: &str =
    "your own permissions: every file you can reach, the network, and construct's own keys";

impl Perms {
    /// Whether this shell command may run without a sandbox. An interrupted
    /// question is not an answer, so it is asked again next time.
    pub async fn unsandboxed(&self, cancel: watch::Receiver<bool>) -> bool {
        if *self.declined_unsandboxed.lock().unwrap_or_else(|e| e.into_inner()) {
            return false;
        }
        let why = crate::config::sandbox_missing().unwrap_or("This computer has no sandbox");
        let req = OperationAsk {
            operation: OPERATION.into(),
            scope: "shell commands".into(),
            detail: format!(
                "{why}. A command allowed to run without one has {OWN_PERMISSIONS}. Set [sandbox] fallback = \"off\" in config.toml to stop asking."
            ),
            headline: Some("This computer can't sandbox shell commands. Run them without one?".into()),
            ..Default::default()
        };
        let allowed = self.operation(req, cancel.clone()).await;
        if !allowed && !*cancel.borrow() {
            *self.declined_unsandboxed.lock().unwrap_or_else(|e| e.into_inner()) = true;
        }
        allowed
    }
}
