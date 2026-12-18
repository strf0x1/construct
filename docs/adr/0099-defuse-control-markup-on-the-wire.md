# 0099 — Defuse control markup on the wire and restore it after salvage

Status: accepted, 2026-12-18.

## Context

A model can quote a file or web page in its reply. If the quoted text carries
syntax the harness parses — `<think>` / `</think>` for leaked reasoning,
`<tool_call>` / `<function=...>` / `[TOOL_CALLS]` for opt-in prose tool-call
salvage — the parser cannot tell the model's own marker from copied data. The
same class of bug in oh-my-pi ran quoted `<tool_call>` as a shell command,
split quoted edits into directives, and hid the rest of a reply after a quoted
`<think>` (threat.exposed, 2026-12-18).

Construct has no inline edit recovery and its edit tool is exact-text
replacement, so the edit-directive bugs do not apply. Its stream splitter and
opt-in salvage do parse prose, and neither knew whether text came from the
model or from a tool result.

## Decision

- **Defuse on the wire.** `Message::wire` inserts a zero-width space into
  control markers in message content, content parts and tool-call arguments
  before they reach the model. Defusing covers the reasoning tags the stream
  parses (`<think>`, `</think>`, `<response>`, `</response>`) and the tool-call
  syntax salvage and the nudge scan (`<tool_call`, `</tool_call>`, `<function=`,
  `<function_call>`, `[TOOL_CALLS]`, `<|tool_call`, `<｜tool▁call`). A copied
  marker reaches the model broken and cannot be tokenized or parsed as live
  syntax.
- **Restore after salvage.** A model reply's content, reasoning, parts and
  tool-call arguments get the zero-width space taken back out. In the agent
  loop this runs after `salvage_tool_calls`, so a quoted defused call is never
  salvaged; tool arguments are restored before execution so edited/written
  files keep the original bytes. Other completion paths restore before their
  caller consumes the message.
- **Fences and positions.** Salvage and the text-tool-call nudge scan ignore
  Markdown fenced blocks, tracking fence character and length so an inner
  shorter row cannot close an outer fence. The stream splitter treats
  `<think>` as a marker only before visible content starts, and only strips
  `</response>` inside the response wrapper after a thought; later markers are
  quoted text.

## Consequences

Quoting a file containing control markup is safe even when the model obeys no
extra instruction: the wire copy is broken and the reply prints the original.
Visual text is unchanged (zero-width space), and prompt prefixes stay stable
because the same journal message always defuses the same way.

Defusing is not a substitute for judging model intent: a model that retypes a
live marker from memory, an image or a summary can still trigger a live
parser. Salvage remains opt-in; the nudge never runs a call. Markup inside
`reasoning_details` is left untouched so provider signatures stay valid.

## Evidence

Reproduced on 2026-12-18 with a scripted model in a temporary work tree: a
fenced `<think>` quote hid the warning after it, and an opt-in salvage run
executed a fenced quoted `write` call and created a canary file. After the
change both stay text; e2e regressions are `stream::quoted_think_tag_*`,
`stream::tool_results_defuse_*`, `stream::fenced_out_of_band_*` and
`stream::tool_call_arguments_restore_*` in `crates/construct-dev/tests/stream.rs`.
