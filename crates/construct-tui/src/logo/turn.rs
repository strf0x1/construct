//! The tagline turning from what construct claims into what it learned:
//! the splash draws the learned line, and this effect shows the claim over
//! it until `wait` runs out, then decodes column by column, left to right,
//! into the line beneath, and the new line's ◆ glints as it lands. A column
//! both lines share holds still. Like all of construct's motion, it swaps
//! glyphs and foreground colors only.

use super::CLAIM;
use super::pixels::Rng;
use crate::motion::splash::TAGLINE;
use crate::motion::{WHITE, own};
use crate::theme::{ACCENT2, CYAN, DIM, FAINT, SOFT, lerp};
use tachyonfx::{Effect, Interpolation, fx};

/// How long the turn itself takes, once the claim has been read.
const TURN_MS: u32 = 950;

const NOISE: [char; 14] = ['a', 'e', 'k', 'r', 's', 'x', '0', '1', '7', '/', ':', '<', '>', '+'];

/// When an intro's tagline entrance ends, in ms from the intro's start: the
/// turn waits for it, so the claim is read before it turns.
pub(crate) fn settled(intro: &[(usize, Effect)]) -> u32 {
    let ends = intro.iter().filter(|(k, _)| *k == TAGLINE).filter_map(|(_, e)| e.timer());
    ends.map(|t| t.duration().as_millis()).max().unwrap_or(0)
}

/// Over the tagline's rect: the claim, `from_x` columns in, for `wait` ms,
/// then the turn into what the buffer holds.
pub(crate) fn turn(from_x: u16, wait: u32, seed: u64) -> Effect {
    let claim: Vec<char> = format!("◆ {CLAIM}").chars().collect();
    let total = wait + TURN_MS;
    fx::effect_fn_buf(Rng::new(seed), (total, Interpolation::Linear), move |rng, ctx, buf| {
        let a = ctx.area;
        let alpha = ctx.timer.alpha();
        if alpha >= 1.0 {
            return;
        }
        let t = ((alpha * total as f32 - wait as f32) / TURN_MS as f32).max(0.0);
        let w = a.width.max(1) as f32;
        for dx in 0..a.width {
            let old = dx.checked_sub(from_x).and_then(|i| claim.get(i as usize)).copied().unwrap_or(' ');
            let cell = &mut buf[(a.x + dx, a.y)];
            let new = cell.symbol().chars().next().unwrap_or(' ');
            let (start, lock) = (dx as f32 / w * 0.55, dx as f32 / w * 0.55 + 0.25);
            if old == new || (old == ' ' && new == ' ') {
                continue;
            }
            if t <= start {
                cell.set_symbol(&old.to_string()).set_fg(if old == '◆' { ACCENT2 } else { SOFT });
            } else if t < lock {
                let c = NOISE[(rng.next() * NOISE.len() as f32) as usize % NOISE.len()];
                cell.set_symbol(&c.to_string()).set_fg(lerp(FAINT, DIM, rng.next()));
            } else if t < lock + 0.12 {
                cell.set_fg(lerp(CYAN, own(cell.fg), (t - lock) / 0.12));
            } else if new == '◆' && t > 0.82 {
                cell.set_fg(lerp(ACCENT2, WHITE, ((t - 0.82) / 0.18 * std::f32::consts::PI).sin()));
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::style::{Color, Style};
    use tachyonfx::EffectRenderer;

    const LEARNED: &str = "◆ 7 skills learned · 23 things remembered";

    /// The learned line drawn, then `fx` run `ms` further: the row's text.
    fn at(fx: &mut Effect, ms: u32) -> (String, Buffer) {
        let area = Rect::new(0, 0, 44, 1);
        let mut b = Buffer::empty(area);
        b.set_string(0, 0, LEARNED, Style::new().fg(SOFT).bg(Color::Rgb(1, 2, 3)));
        b.render_effect(fx, area, tachyonfx::Duration::from_millis(ms));
        let text = (0..area.width).map(|x| b[(x, 0)].symbol().to_string()).collect::<String>();
        (text.trim_end().to_string(), b)
    }

    #[test]
    fn the_claim_shows_then_turns_into_the_line_beneath() {
        let mut fx = turn(2, 600, 7);
        let (held, _) = at(&mut fx, 300);
        assert_eq!(held, format!("  ◆ {CLAIM}"), "the claim, where it was centered");
        let (mid, b) = at(&mut fx, 300 + TURN_MS / 2); // halfway through the turn
        assert!(mid != held && mid != LEARNED, "partway: {mid}");
        let drawn = b.content.iter().take(LEARNED.chars().count());
        assert!(drawn.into_iter().all(|c| c.bg == Color::Rgb(1, 2, 3)), "never a background");
        let (done, _) = at(&mut fx, TURN_MS / 2 + 20);
        assert_eq!(done, LEARNED);
        assert!(fx.done());
    }
}
