# 0085 — Vision: images ride by reference, bytes join at send time

Status: accepted. 2026-12-11.

## Context

ADR 0084 draws a PNG the agent reads in the user's terminal, but the model
only gets words. Models that take images (OpenRouter lists their input
modalities; local llama.cpp and vLLM servers serve Qwen-VL and LFM-VL) could
see the file itself. Four constraints shaped how:

- Most OpenAI-compatible providers accept only text in a `tool` message.
  OMP sends tool-result images as a following `user` message.
- The journal keeps every `Message` verbatim. Base64 images there would
  make it hundreds of times larger and turn up in full-text search, history
  queries and exports.
- The harness sizes requests from their serialized body: compaction plans
  against `body bytes / bytes_per_token`, and that ratio is learned from the
  body bytes and the prompt tokens the provider reports. Base64 in the body
  would make one screenshot look like 300k tokens and wreck the ratio.
- Many readers (the learner's evidence, resume, the TUI, `dedup`) treat a
  `user` message as the person speaking.

## Decision

1. **A model sees images when its entry is tagged `vision`.** The tag comes
   from the provider's list (`architecture.input_modalities`, already turned
   into the tag by `overlay.rs`) or from the user's catalog entry
   (`tags = ["vision"]`, for servers whose list says nothing).
   `Config::sees_images` reads it. `Agent::body` passes it to the request and
   to `Ctx::sees_images` before every request, so a `/model` switch takes
   effect for the very next tool call.
2. **A tool attaches pixels through `Output::image`, and only when
   `Ctx::sees_images` is on.** `read` attaches PNG, JPEG and GIF up to 5 MB.
   WebP is not attached, because llama.cpp's loader cannot read it; neither
   is anything larger. The result text tells the model what happened in each
   case ("attached below for you to see", "too big to attach", or "pixels
   are not sent"), so it never claims to see what it was not sent.
3. **The journal keeps references; the bytes live in a blob store.** The
   agent writes each image to `projects/<id>/blobs/<sha256>` (written
   atomically, content-addressed, never deleted) and puts an `ImageRef`
   (`blob`, `mime`, `name`, `width`, `height`) in the tool message's new
   `images` field. Resume reads the same blobs back. A reference whose blob
   is missing is dropped before the wire (`Blobs::present`).
4. **The image message exists only on the wire.** `llm::image::wire_messages`
   sends tool messages as text. After each run of tool messages carrying
   images, it adds one `user` message with an `image_url` part per image,
   each labelled with its file name. No reader of history ever sees that
   message.
5. **Bytes join last.** The parts' URLs are `construct-blob:<mime>;<sha>`
   placeholders. The agent measures and journals the placeholder body, then
   `Blobs::inline` swaps in `data:` URLs just before `stream_body`.
   Compaction's size and the bytes-per-token measurement leave base64 out,
   and add an estimate of each image's tokens instead (`ImageRef::tokens`:
   the long edge scaled to 1568 px, 784 pixels per token).
6. **Images age out after three rounds** (`KEEP_ROUNDS`). An older image
   leaves the wire, but its tool message's text stays, and reading the file
   again attaches it again. The compaction planner needs no change.

## Consequences

- No other provider format is supported: Anthropic's native image blocks
  are out of scope, and the `openai` dialect sends only standard
  `image_url` parts.
- A long session does not pay for every screenshot it took. A model may
  lose sight of an image it still wanted; it has to read the file again.
- The token estimate is rough. Providers count differently (Qwen-VL by
  28-pixel patches, OpenAI by 512-pixel tiles), and the overflow recovery
  in `compact::overflow` remains the backstop.
- Secrets in a screenshot reach the model: the redactor reads text only.
- Blobs are never collected. A session that reads many large images grows
  the project directory; a sweep would compare blob names against the
  journal's references.
- Images are not resized. A 4K screenshot is sent whole, up to the 5 MB cap.
- Still not done: ACP image content blocks for clients, MCP tool images
  (`mcp/content.rs`) and pasted images all fit this design. They would
  attach bytes through `Output::image` or a user message's `images`.

## Evidence

- E2e `crates/construct-dev/tests/vision.rs` runs the real binary against
  the scripted endpoint:
  - A model tagged `vision` gets one `data:image/png` URL holding the file's
    exact bytes, in a `user` message right after the tool result.
  - The `tool_result` row names a 64-character blob, and the blob file holds
    the bytes. No journal row contains base64. Every `request` row's
    `bytes` stays under 40 KB, while the image alone is 120 KB.
  - A `--resume` sends the same URL again.
  - An untagged model gets no image and no placeholder.
- Unit tests in `llm/image.rs` cover wire order, aging and the token
  estimate. Tests in `blobs.rs` cover dedup, inlining, missing blobs and
  path safety; tests in `tools/builtin/image.rs` cover attach decisions,
  wording and JPEG size.
- Real model, 2026-12-11: patchcable `llamacpp/qwen4-gsq-iq3s-mtp-vision`,
  tagged in the catalog, with a 480×240 PNG of a red circle, a yellow square
  and a green triangle.
  - Asked to use `read`, it named all three shapes, their colors and their
    left-to-right order. It called only `glob` and `read`, no shell.
  - Prompt tokens went from 1678 to 1895 on the request that carried the
    image (+217). The estimate for the image alone was 147 tokens.
  - In an earlier run the prompt only said "Read shapes.png", and the model
    analyzed the pixels with ImageMagick through `bash` instead.
