//! Classic: the heavy box-drawing `CONSTRUCT` the splash has always shown,
//! traced in by a luminous beam with a sheen after (ADR 0065). It is also
//! the fallback for a terminal too narrow for the others, down to the
//! one-line `◆ construct`, which the same intro suits.

use super::{Art, Logo, Stage, gradient};
use crate::motion::splash::{HINTS, ROWS, RULE, TAGLINE, TITLE};
use crate::motion::{beam_reveal, rule_draw, sheen};
use crate::theme::{ACCENT, ACCENT2, CYAN};
use tachyonfx::{Effect, fx};

pub(super) const LOGO: Logo = Logo { name: "classic", art, intro, exit: None };

const ROWS_ART: [&str; 3] = [
    "┏━━ ┏━┓ ┏┓┃ ┏━━ ━┳━ ┏━┓ ┃ ┃ ┏━━ ━┳━",
    "┃   ┃ ┃ ┃┗┫ ┗━┓  ┃  ┣┳┛ ┃ ┃ ┃    ┃ ",
    "┗━━ ┗━┛ ┃ ┃ ━━┛  ┃  ┃┗━ ┗━┛ ┗━━  ┃ ",
];
const WIDTH: u16 = 35;

fn art(width: u16) -> Option<Art> {
    let rows: Vec<String> = ROWS_ART.iter().map(|r| r.to_string()).collect();
    (width >= WIDTH + 4).then(|| Art { rows: gradient(&rows, true), width: WIDTH, subs: vec![] })
}

fn intro(_: &Stage) -> Vec<(usize, Effect)> {
    let cascade = |delay: u32, ms: u32, edge| fx::prolong_start(delay, beam_reveal(ms, edge));
    vec![
        (TITLE, fx::sequence(&[beam_reveal(850, CYAN), fx::sleep(80), sheen(680)])),
        (TAGLINE, cascade(320, 550, ACCENT2)),
        (RULE, fx::prolong_start(420, rule_draw(520))),
        (ROWS, cascade(560, 550, ACCENT)),
        (HINTS, cascade(740, 520, ACCENT)),
    ]
}
