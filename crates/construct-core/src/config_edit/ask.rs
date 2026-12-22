//! Asking the user about a brokered edit: inert changes apply, locked ones are
//! refused, ordinary grants share one panel, and a loosening asked alone gets
//! its own panel, once or deny only, with a red effect line (#581).
//!
//! The design choice: what the user sees comes from the judged changes and
//! `effect`, never from the model's text, and a solo loosening is never
//! batched with any other change.

use super::effect;
use super::judge::Judged;
use super::show::fragment_diff;
use super::{Broker, DANGER_PREFIX, Fate};
use crate::config::Config;
use crate::config::class::Class;
use crate::permission::{OperationAsk, Verdict};

impl Broker<'_> {
    /// Each change's fate: inert applies, locked is refused, ordinary grants
    /// share one question, and a loosening that must be asked alone gets its
    /// own question, once or deny only (#581).
    pub(super) async fn decide(
        &self,
        judged: &[Judged],
        seen: &toml::Table,
        shown: &toml::Table,
        merged: &Config,
    ) -> Vec<Fate> {
        let mut fates: Vec<Fate> = judged
            .iter()
            .map(|j| match j.class {
                Class::Inert => Fate::Applied,
                Class::Locked => Fate::Refused(j.reason.clone().unwrap_or_default()),
                Class::Grant { .. } => Fate::Unanswered,
            })
            .collect();
        let batch: Vec<usize> = judged
            .iter()
            .enumerate()
            .filter(|(_, j)| matches!(j.class, Class::Grant { alone: false }))
            .map(|(i, _)| i)
            .collect();
        if !batch.is_empty() {
            let grants: Vec<&Judged> = batch.iter().map(|&i| &judged[i]).collect();
            let answer =
                self.perms.config_grant(self.question(&grants, seen, shown, merged, false), self.cancel.clone()).await;
            for &i in &batch {
                fates[i] = match answer {
                    Some(Verdict::Once) => Fate::Approved,
                    Some(Verdict::Session) => Fate::Session,
                    Some(_) => Fate::Denied,
                    None => Fate::Unanswered,
                };
            }
        }
        let alone: Vec<usize> = judged.iter().enumerate().filter(|(_, j)| j.class.alone()).map(|(i, _)| i).collect();
        for i in alone {
            let grants = [&judged[i]];
            let answer =
                self.perms.config_grant(self.question(&grants, seen, shown, merged, true), self.cancel.clone()).await;
            fates[i] = match answer {
                Some(Verdict::Once) => Fate::Approved,
                Some(_) => Fate::Denied,
                None => Fate::Unanswered,
            };
        }
        fates
    }

    /// The one question: the diff of what widens access, every secret it
    /// starts sending somewhere new, what each unit will do, and any higher
    /// layer that will hide it. A loosening asked alone carries one red line
    /// stating its effect, never batched with other changes (#581).
    fn question(
        &self,
        grants: &[&Judged],
        seen: &toml::Table,
        shown: &toml::Table,
        merged: &Config,
        alone: bool,
    ) -> OperationAsk {
        let mut lines: Vec<String> =
            grants.iter().flat_map(|j| &j.sends).map(|(what, to)| format!("! sends {what} to {to}")).collect();
        let docs = effect::docs();
        for j in grants {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.push(fragment_diff(&j.change.path, seen, shown));
            let effect = effect::effect(j, self.cwd, &docs);
            lines.push(if alone { format!("{DANGER_PREFIX}{effect}") } else { format!("= {effect}") });
            for warning in effect::override_warnings(&j.change, merged, self.layer) {
                lines.push(format!("! {warning}"));
            }
        }
        let mut secrets: Vec<String> = grants.iter().flat_map(|j| &j.sends).map(|(what, _)| what.clone()).collect();
        secrets.dedup();
        let session = !alone && !grants.is_empty() && grants.iter().all(|j| effect::can_apply_live(&j.change));
        OperationAsk {
            scope: self.target_path().display().to_string(),
            headline: Some("The agent wants to change these settings, which widen what it can reach:".into()),
            detail: lines.join("\n"),
            secrets,
            once_only: alone || !session,
            ..Default::default()
        }
    }
}
