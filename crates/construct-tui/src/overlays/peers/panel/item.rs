//! Popup item identity and the list of items a peer row offers.

use super::super::types::{PeerRow, Standing};
use super::Item;

impl Item {
    /// Identity across polls: a new code, question or sudo request is a new item.
    pub(super) fn key(&self) -> String {
        match self {
            Item::Join(p) => format!("join\0{}\0{}", p.id, p.code.as_deref().unwrap_or_default()),
            Item::Ask(p, n) => format!("ask\0{}\0{n}\0{}", p.id, p.questions[*n].title),
            Item::Sudo(p) => {
                let req = p.sudo.as_ref().map_or(0, |s| s.request);
                format!("sudo\0{}\0{req}\0{}", p.id, p.sudo.as_ref().map_or(0, |s| s.ask.attempt))
            }
        }
    }
}

/// Every item `row` could put on the popup.
pub(super) fn open_items(row: &PeerRow) -> Vec<String> {
    let join = (row.standing == Standing::Pending && row.code.is_some()).then(|| Item::Join(row.clone()));
    let sudo = row.sudo.is_some().then(|| Item::Sudo(row.clone()));
    join.into_iter()
        .chain(sudo)
        .chain((0..row.questions.len()).map(|n| Item::Ask(row.clone(), n)))
        .map(|i| i.key())
        .collect()
}
