//! Today's splash, as shipped: heavy box-drawing letters, a beam trace and a
//! sheen. The baseline every other variant is judged against.

use super::{TagFx, Title, Variant, gradient_rows, narrow};
use crate::fx::{beam_reveal, cascade, rule_draw, sheen};
use crate::splash::{Part, Placed};
use crate::theme::{ACCENT, ACCENT2, CYAN};
use tachyonfx::{Effect, fx};

const LOGO: [&str; 3] = [
    "┏━━ ┏━┓ ┏┓┃ ┏━━ ━┳━ ┏━┓ ┃ ┃ ┏━━ ━┳━",
    "┃   ┃ ┃ ┃┗┫ ┗━┓  ┃  ┣┳┛ ┃ ┃ ┃    ┃ ",
    "┗━━ ┗━┛ ┃ ┃ ━━┛  ┃  ┃┗━ ┗━┛ ┗━━  ┃ ",
];

pub const VARIANT: Variant = Variant { name: "current", takes: &["beam"], tag: TagFx::Beam, title, intro };

fn title(w: u16) -> Title {
    if w < 39 {
        return narrow();
    }
    let rows: Vec<String> = LOGO.iter().map(|s| s.to_string()).collect();
    Title { rows: gradient_rows(&rows, true), width: 35, subs: vec![] }
}

fn intro(_take: usize, _p: &Placed) -> Vec<(Part, Effect)> {
    vec![
        (Part::Title, fx::sequence(&[beam_reveal(850, CYAN), fx::sleep(80), sheen(680)])),
        (Part::Tagline, cascade(320, 550, ACCENT2)),
        (Part::Rule, fx::prolong_start(420, rule_draw(520))),
        (Part::Rows, cascade(560, 550, ACCENT)),
        (Part::Hints, cascade(740, 520, ACCENT)),
    ]
}
