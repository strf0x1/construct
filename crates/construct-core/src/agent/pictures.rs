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
pub(super) struct Pictures(Mutex<HashMap<String, ImageRef>>);

impl Pictures {
    /// Keep call `id`'s image; a failed write is a note, not an error.
    pub(super) fn keep(&self, blobs: &Blobs, id: &str, img: Image, journal: &Writer, tx: &Events) {
        match blobs.put(&img.bytes) {
            Ok(blob) => {
                let (width, height) = img.size.unzip();
                let r = ImageRef { blob, mime: img.mime.into(), name: img.name, width, height };
                #[expect(clippy::unwrap_used, reason = "poisoned lock: a tool task panicked holding it")]
                self.0.lock().unwrap().insert(id.into(), r);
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

    /// The images call `id` returned, for its message.
    pub(super) fn take(&self, id: &str) -> Vec<ImageRef> {
        #[expect(clippy::unwrap_used, reason = "poisoned lock: a tool task panicked holding it")]
        self.0.lock().unwrap().remove(id).into_iter().collect()
    }
}
