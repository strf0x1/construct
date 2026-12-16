//! Images the tools of one batch returned, between the call that read them
//! and the tool message that carries them: each one's bytes go to the blob
//! store as its call ends, and its reference rides on that call's message
//! (ADR 0085). A blob that cannot be written loses only the picture; the
//! call's text already says what the file is.

use crate::blobs::Blobs;
use crate::event::{Event, Events};
use crate::journal::Writer;
use crate::llm::ImageRef;
use crate::tools::Image;
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Default)]
pub(super) struct Pictures(Mutex<HashMap<String, Vec<ImageRef>>>);

impl Pictures {
    /// Keep the images call `id` returned; a failed write loses one picture,
    /// not the call: its text already says what the file is. Returns the
    /// references kept, so the `ToolEnd` event can carry them while the
    /// message that follows the batch takes them.
    pub(super) fn keep(
        &self,
        blobs: &Blobs,
        id: &str,
        images: Vec<Image>,
        journal: &Writer,
        tx: &Events,
    ) -> Vec<ImageRef> {
        let mut refs = Vec::with_capacity(images.len());
        for img in images {
            match blobs.put(&img.bytes) {
                Ok(blob) => {
                    let (width, height) = img.size.unzip();
                    refs.push(ImageRef { blob, mime: img.mime.into(), name: img.name, width, height });
                }
                Err(e) => journal.emit(
                    Event::Note {
                        class: "tool".into(),
                        kind: "image_not_kept".into(),
                        detail: format!("{}: {e}", img.name),
                        count: 1,
                    },
                    tx,
                ),
            }
        }
        if !refs.is_empty() {
            #[expect(clippy::unwrap_used, reason = "poisoned lock: a tool task panicked holding it")]
            self.0.lock().unwrap().insert(id.into(), refs.clone());
        }
        refs
    }

    /// The images call `id` returned, for its message.
    pub(super) fn take(&self, id: &str) -> Vec<ImageRef> {
        #[expect(clippy::unwrap_used, reason = "poisoned lock: a tool task panicked holding it")]
        self.0.lock().unwrap().remove(id).unwrap_or_default()
    }
}
