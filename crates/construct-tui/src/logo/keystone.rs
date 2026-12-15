//! Keystone: the classic idea (geometric capitals, three rows, blue to
//! lavender) redrawn in half-block pixels, so strokes are solid and corners
//! round off. It drops in from the top, lands with a bounce and a puff of
//! dust, holds a beat, then a blade cuts it on a diagonal and the halves part
//! and flicker out (the lab's "drop + slice", ADR 0095). The splash then
//! rests without it: the tagline, model and hints stay where they were.

use super::follow::{Tagline, after};
use super::{Art, Logo, Stage, cut, font, gradient};
use crate::motion::sheen;
use crate::motion::splash::{HALO, SKY, TITLE};
use tachyonfx::{Effect, fx};

pub(super) const LOGO: Logo = Logo { name: "keystone", art, intro };

/// When the blade comes, and how long the cut takes to play out.
const SLICE_AT: u32 = 2100;
const SLICE_MS: u32 = 1100;

fn art(width: u16) -> Option<Art> {
    let rows = font::wordmark_half();
    let w = rows.first().map_or(0, |r| r.chars().count()) as u16;
    (width >= w + 4).then(|| Art { rows: gradient(&rows, false), width: w, subs: vec![] })
}

fn intro(stage: &Stage) -> Vec<(usize, Effect)> {
    let slice = cut::slice(SLICE_MS, stage.title_in(HALO), stage.seed, stage.cut.clone());
    let mut v = vec![
        (SKY, cut::drop(1000, stage.title_in(SKY), stage.seed)),
        (TITLE, fx::prolong_start(1000, sheen(620))),
        (HALO, fx::delay(SLICE_AT, slice)),
    ];
    v.extend(after(480, Tagline::Beam, true, stage.seed));
    v
}
