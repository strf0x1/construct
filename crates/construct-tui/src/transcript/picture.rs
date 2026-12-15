//! Pictures under tool blocks: a finished tool whose result names a PNG
//! (`{"image": {...}}` in its data, as `read` gives for an image file) gets
//! the picture drawn below its line, and the frame's protocol bytes are
//! collected here for `app` to write before the cells that show them.

use super::tool::RenderCtx;
use super::{Block, Transcript};
use crate::picture::Pictures;
use construct_core::config::ReasoningMode;
use ratatui::text::Line;
use serde_json::Value;

impl Transcript {
    /// A transcript that draws pictures when the terminal does and presents
    /// reasoning as `reasoning` (#522), the level `[tui]` asks for.
    pub(crate) fn with_pictures(reasoning: ReasoningMode) -> Self {
        Self { pictures: Pictures::from_env(), reasoning, ..Self::default() }
    }

    /// Read the cell size again after a resize.
    pub(crate) fn refresh_pictures(&mut self) {
        self.pictures.refresh_cell();
    }

    /// Give block `i` the picture its tool's `data` names, if any can be drawn.
    pub(super) fn attach_picture(&mut self, i: usize, data: Option<&Value>) {
        let Some(pic) = data.and_then(|d| self.pictures.picture(d)) else { return };
        if let Some(b) = self.blocks.get_mut(i) {
            b.picture = Some(pic);
            b.version += 1;
        }
    }

    /// The protocol bytes this frame needs before its cells are written:
    /// each picture's data once, and a new placement when the transcript is
    /// `width` columns and its grid changed. A picture whose file is gone
    /// is dropped and its block drawn without it.
    pub(crate) fn picture_sequences(&mut self, width: u16) -> String {
        let width = width.saturating_sub(1); // as `frame` lays blocks out
        let mut out = String::new();
        for b in &mut self.blocks {
            let Some(pic) = &b.picture else { continue };
            match self.pictures.sequences(pic, width) {
                Some(s) => out.push_str(&s),
                None => {
                    b.picture = None;
                    b.version += 1;
                }
            }
        }
        out
    }
}

impl Block {
    /// The rows showing this block's picture, when the terminal draws one.
    pub(super) fn picture_lines(&self, ctx: RenderCtx) -> Vec<Line<'static>> {
        match (&self.picture, ctx.cell) {
            (Some(pic), Some(cell)) => pic.lines(cell, ctx.width as u16),
            _ => Vec::new(),
        }
    }
}
