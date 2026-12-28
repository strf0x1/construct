//! The start of a user's turn: loading an invoked skill and putting the
//! user's message in the conversation. Nothing routes the request: the model
//! switches on what it needs itself (ADR 0081). A turn that job completions
//! start (`wake`) has none of this.

use super::{Agent, Event, Events};
use crate::llm::{ImageRef, Message};
use crate::tools::Group;
use anyhow::Result;

/// What the user submitted: the text, a `/<skill>` invocation (name, SKILL.md,
/// the exact slash line), the client's idempotency key, and any images the
/// client sent with the prompt (issue #490), as `(mime, bytes)`.
pub(super) struct UserTurn<'a> {
    pub text: &'a str,
    pub invoked: Option<(&'a str, String, String)>,
    pub key: Option<String>,
    pub images: Vec<(String, Vec<u8>)>,
    pub submitted: Option<String>,
}

impl Agent {
    /// Forget a cancel left over from an earlier turn. Every entry point but
    /// `turn_keyed` calls it as the turn begins; ACP clears the flag when it
    /// accepts the prompt instead, so a cancel between then and here is kept.
    pub(super) fn rearm(&self) {
        self.cancel_tx.send_replace(false);
    }

    pub async fn turn(&mut self, text: &str, tx: &Events) -> Result<()> {
        self.rearm();
        self.turn_keyed(text, vec![], None, tx).await
    }

    /// A turn whose prompt carries the client's idempotency key, journaled on
    /// its `Submitted` row (contract 1.3.0 §12), and any images the client
    /// sent with it (issue #490). The caller has already made sure the key is
    /// new to this session. Unlike `turn`, it leaves the cancel flag as it
    /// finds it: the caller clears it when it accepts the prompt, so a cancel
    /// that arrives before the turn starts still stops it.
    pub async fn turn_keyed(
        &mut self,
        text: &str,
        images: Vec<(String, Vec<u8>)>,
        key: Option<String>,
        tx: &Events,
    ) -> Result<()> {
        self.run_turn(Some(UserTurn { text, invoked: None, key, images, submitted: None }), tx).await
    }

    /// A turn the user started with `/<skill> text`: the skill's SKILL.md (as
    /// the `skill` tool returns it) goes into the user message ahead of
    /// `text`, and an `invoke` event records which skill it was. A skill that
    /// is gone by now is an error and no turn.
    pub async fn invoke(&mut self, skill: &str, text: &str, tx: &Events) -> Result<()> {
        self.invoke_as(skill, text, &format!("/{skill} {text}"), tx).await.map(|_| ())
    }

    /// Preserve the exact submitted slash line separately from skill injection.
    /// False when no turn ran: the skill was gone, which is only an `Error`.
    pub async fn invoke_as(&mut self, skill: &str, text: &str, original: &str, tx: &Events) -> Result<bool> {
        if let Some((server, prompt)) = skill.strip_prefix("mcp:").and_then(|s| s.split_once(':')) {
            return self.invoke_mcp_prompt(server, prompt, text, original, tx).await;
        }
        if skill == crate::skills::CREATOR {
            let body = format!("[built-in]\n{}", crate::skills::creator_body());
            let prompt = if text.trim().is_empty() { crate::skills::CREATOR_DEFAULT_PROMPT } else { text };
            let invoked = Some((crate::skills::CREATOR, body, original.to_string()));
            self.rearm();
            return self
                .run_turn(Some(UserTurn { text: prompt, invoked, key: None, images: vec![], submitted: None }), tx)
                .await
                .map(|()| true);
        }
        match self.ctx.skills().load(skill, None) {
            Ok(body) => {
                let invoked = Some((skill, body, original.to_string()));
                self.rearm();
                self.run_turn(Some(UserTurn { text, invoked, key: None, images: vec![], submitted: None }), tx)
                    .await
                    .map(|()| true)
            }
            Err(e) => {
                self.journal.emit(Event::Error { message: e }, tx);
                Ok(false)
            }
        }
    }

    async fn invoke_mcp_prompt(
        &mut self,
        server: &str,
        prompt: &str,
        args: &str,
        original: &str,
        tx: &Events,
    ) -> Result<bool> {
        if server.is_empty() || prompt.is_empty() {
            self.journal.emit(Event::Error { message: format!("bad MCP prompt invocation: {original}") }, tx);
            return Ok(false);
        }
        let declared: Vec<String> = self
            .mcp
            .list_prompts(server)
            .await
            .ok()
            .into_iter()
            .flatten()
            .filter(|p| p.name == prompt)
            .flat_map(|p| p.arguments)
            .collect();
        let arg_map = crate::mcp::parse_prompt_args(args, &declared);
        match self.mcp.get_prompt(server, prompt, arg_map).await {
            Ok(body) => {
                self.rearm();
                self.run_turn(
                    Some(UserTurn {
                        text: &body,
                        invoked: None,
                        key: None,
                        images: vec![],
                        submitted: Some(original.to_string()),
                    }),
                    tx,
                )
                .await
                .map(|()| true)
            }
            Err(e) => {
                self.journal.emit(Event::Error { message: format!("mcp prompt {server}:{prompt}: {e}") }, tx);
                Ok(false)
            }
        }
    }

    pub(super) async fn begin_user_turn(&mut self, user: UserTurn<'_>, tx: &Events) {
        let UserTurn { text, invoked, key, images, submitted } = user;
        let original =
            submitted.or_else(|| invoked.as_ref().map(|(_, _, o)| o.clone())).unwrap_or_else(|| text.to_string());
        let submission = crate::event::Submission { text: original, idempotency_key: key };
        self.journal.emit(Event::Submitted(submission), tx);
        self.enable(self.groups.clone(), tx).await;
        if invoked.is_some() {
            // Its linked files are read with the skill tool.
            self.enable([Group::Skills], tx).await;
            if matches!(&invoked, Some((name, _, _)) if *name == crate::skills::CREATOR) {
                self.enable([Group::SkillWrite], tx).await;
            }
        }
        let mut content = text.to_string();
        if let Some((name, body, _)) = invoked {
            let scope = if name == crate::skills::CREATOR {
                "built-in"
            } else if self.ctx.skills().kit().is_some_and(|k| k.get(name).is_some()) {
                "project"
            } else {
                "global"
            };
            self.journal.emit(Event::Invoke { skill: name.to_string(), scope: scope.to_string() }, tx);
            content = crate::prompt::invoked_skill(name, &body, text);
        }
        // The pictures the client sent ride the user message by reference; the
        // wire shows them only to a model that sees images. A model that sees
        // none is told, so it never claims to have seen what was not sent.
        // Read the model's capability from the config here: before the first
        // request the tool context has not seen a request yet.
        let sees_images = self.cfg.sees_images();
        self.ctx.set_sees_images(sees_images);
        let (images, skipped) = self.store_prompt_images(images, tx);
        let offered = images.len() + skipped;
        if !sees_images && offered > 0 {
            content.push_str(&format!(
                "\n\n<system-reminder>The user's message included {offered} image{}. This model does not see images, so their pixels are not sent.</system-reminder>",
                if offered == 1 { "" } else { "s" }
            ));
        }
        self.push(Message { images, ..Message::user(content) }, tx);
        self.learn.on_user_turn();
    }

    /// Store the pictures a prompt carried, returning their references and the
    /// number the user sent that could not be stored (an unsupported format, or
    /// too big even after [`prepare`](crate::tools::image::prepare) scaled it).
    ///
    /// An attachable picture is stored whether or not this model sees images:
    /// a session resumed on a vision model should send the same pixels, and the
    /// wire gates on `sees_images`. The mime the client claims is not trusted —
    /// the bytes are sniffed — and only a PNG or JPEG over the send edge is
    /// scaled, so a pasted screenshot arrives at the size providers count at.
    fn store_prompt_images(&mut self, images: Vec<(String, Vec<u8>)>, tx: &Events) -> (Vec<ImageRef>, usize) {
        let mut refs = vec![];
        let mut skipped = 0;
        for (_claimed, bytes) in images {
            let Some(img) = crate::tools::image::sniff(&bytes) else {
                skipped += 1;
                continue;
            };
            let prepared = crate::tools::image::prepare(bytes, &img);
            if crate::tools::image::Attach::decide(&img, prepared.bytes.len(), true)
                != crate::tools::image::Attach::Sent
            {
                skipped += 1;
                continue;
            }
            match self.blobs.put(&prepared.bytes) {
                Ok(blob) => {
                    let (width, height) = prepared.size.unzip();
                    let ext = match img.mime {
                        "image/jpeg" => "jpg",
                        "image/gif" => "gif",
                        _ => "png",
                    };
                    refs.push(ImageRef { blob, mime: img.mime.into(), name: format!("image.{ext}"), width, height });
                }
                Err(e) => self.journal.emit(
                    Event::Note {
                        class: "tool".into(),
                        kind: "image_not_kept".into(),
                        detail: format!("image: {e}"),
                        count: 1,
                    },
                    tx,
                ),
            }
        }
        (refs, skipped)
    }
}
