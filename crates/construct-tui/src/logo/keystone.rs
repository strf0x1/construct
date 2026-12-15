//! Keystone: the classic idea (geometric capitals, three rows, blue to
//! lavender) redrawn in half-block pixels, so strokes are solid and corners
//! round off. It drops in from the top, lands with a bounce and a puff of
//! dust, and leaves the way it came in, with flair: when the first turn
//! replaces the splash, a blade cuts it and the halves part and flicker out.

use super::follow::{Tagline, after};
use super::{Art, Logo, Stage, cut, font, gradient};
use crate::motion::sheen;
use crate::motion::splash::{SKY, TITLE};
use tachyonfx::{Effect, fx};

pub(super) const LOGO: Logo = Logo { name: "keystone", art, intro, exit: Some(cut::slice_away) };

fn art(width: u16) -> Option<Art> {
    let rows = font::wordmark_half();
    let w = rows.first().map_or(0, |r| r.chars().count()) as u16;
    (width >= w + 4).then(|| Art { rows: gradient(&rows, false), width: w, subs: vec![] })
}

fn intro(stage: &Stage) -> Vec<(usize, Effect)> {
    let mut v =
        vec![(SKY, cut::drop(1000, stage.title_in(SKY), stage.seed)), (TITLE, fx::prolong_start(1000, sheen(620)))];
    v.extend(after(480, Tagline::Beam, true, stage.seed));
    v
}
