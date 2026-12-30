//! Running the tools the model asked for: contiguous read-only waves in
//! parallel, mutating calls in order, and one tool message per call.
//!
//! The one choice a reader must know: the model-facing switches run first,
//! without the catalog. `ENABLE_TOOLS` changes state and a strategy's own
//! tools (`optchat`'s `zoom`) are answered by the strategy's `Context::call`;
//! both are journaled exactly like a catalog call.

use super::Agent;
use super::deck;
use super::dedup;
use crate::event::{Event, Events};
use crate::llm::{self, Message};
use crate::tools::{Call, ENABLE_TOOLS, OutputKind};
use futures::future::join_all;
use serde_json::Value;
use std::time::Instant;

enum Wave {
    Parallel(Vec<(usize, llm::ToolCall)>),
    Serial(usize, llm::ToolCall),
}

/// Partition pending tool calls into maximal contiguous read-only waves around
/// serialized mutating calls, preserving exact order around every mutation.
fn partition_waves(pending: Vec<(usize, llm::ToolCall)>, is_readonly: impl Fn(&str) -> bool) -> Vec<Wave> {
    let mut waves = Vec::new();
    let mut current = Vec::new();
    for (i, c) in pending {
        if is_readonly(&c.function.name) {
            current.push((i, c));
        } else {
            if !current.is_empty() {
                waves.push(Wave::Parallel(std::mem::take(&mut current)));
            }
            waves.push(Wave::Serial(i, c));
        }
    }
    if !current.is_empty() {
        waves.push(Wave::Parallel(current));
    }
    waves
}

impl Agent {
    /// A turn's start, for its tools: the per-turn counters reset, and live
    /// tools (operator tool scripts, #417) reloaded, their notes journaled.
    /// Any live-tool change invalidates the cached tool definitions for the
    /// upcoming turn (never mid-turn).
    pub(super) fn tools_turn_began(&mut self, tx: &Events) {
        self.ctx.turn_began();
        let (notes, changed) = self.catalog.refresh_live_report();
        for n in notes {
            self.journal.emit(Event::Note { class: n.class, kind: n.kind, detail: n.detail, count: 1 }, tx);
        }
        if changed {
            self.invalidate_tool_defs();
        }
    }

    /// Push a group of tool messages that are ready together in one journal
    /// commit. The rows are durable before the first event is sent (ADR 0034,
    /// #248).
    fn push_batch(&mut self, messages: Vec<Message>, tx: &Events) {
        let events = messages.iter().cloned().map(Event::for_message).collect();
        self.journal.emit_batch(events, tx);
        for m in messages {
            self.context.push(m);
        }
    }

    /// Execute a single tool call, recording `ToolStart`/`ToolEnd` and returning
    /// `(ok, output, verified)`.
    async fn run_one(&self, kept: &super::pictures::Pictures, tx: &Events, c: llm::ToolCall) -> (bool, String, bool) {
        self.journal.emit(
            Event::ToolStart { id: c.id.clone(), name: c.function.name.clone(), args: c.function.arguments.clone() },
            tx,
        );
        let before = deck::before_tool(self.boundary.as_ref()).await;
        let t = Instant::now();
        let call = Call::new(&c.id, self.journal.clone(), tx.clone()).with_catalog(self.catalog.clone());
        let r = self.catalog.call_from_model(&self.ctx, &call, &c.function.name, &c.function.arguments).await;
        let ms = t.elapsed().as_millis() as u64;
        let (ok, mut out, kind, mut data, code, images, verified) = match r {
            Ok(o) => (true, o.text, o.kind, o.data, None, o.images, o.verified),
            Err(e) => (
                false,
                format!("Error: {}", e.message),
                e.kind,
                e.data.map(|d| *d),
                Some(e.code.to_string()),
                vec![],
                false,
            ),
        };
        deck::after_tool(self.boundary.as_ref(), before, &mut out).await;
        let scrubbed = self.ctx.redact(&out);
        if scrubbed.count > 0 {
            out = scrubbed.text;
            data = match data {
                Some(Value::Object(mut m)) => {
                    let prev = m.get("redacted").and_then(Value::as_u64).unwrap_or(0);
                    m.insert("redacted".into(), serde_json::json!(prev + scrubbed.count as u64));
                    Some(Value::Object(m))
                }
                None => Some(serde_json::json!({ "redacted": scrubbed.count })),
                other => other,
            };
            let s = if scrubbed.count == 1 { "" } else { "s" };
            self.journal.emit(
                Event::Note {
                    class: "sandbox".into(),
                    kind: "secret_redacted".into(),
                    detail: format!("{}: redacted {} secret{s}", c.function.name, scrubbed.count),
                    count: scrubbed.count as u32,
                },
                tx,
            );
        }
        let images = kept.keep(&self.blobs, &c.id, images, &self.journal, tx);
        self.journal.emit(
            Event::ToolEnd {
                id: c.id.clone(),
                name: c.function.name.clone(),
                ok,
                output: out.clone(),
                ms,
                kind,
                data,
                code,
                images,
            },
            tx,
        );
        (ok, out, verified)
    }

    /// Run `calls` and push one tool message per call. Returns one
    /// [`nudge::ToolOutcome`] per call so the turn loop can track unverified
    /// edits without naming tools. `cut` is the refusal the last call gets
    /// when the reply was cut off while writing it.
    pub(super) async fn run_tools(
        &mut self,
        calls: &[llm::ToolCall],
        cut: Option<&str>,
        tx: &Events,
    ) -> Vec<super::nudge::ToolOutcome> {
        let mut results: Vec<Option<(bool, String, bool, bool)>> = vec![None; calls.len()];
        let own: Vec<String> = self
            .context
            .tools()
            .iter()
            .filter_map(|d| d.pointer("/function/name").and_then(Value::as_str).map(str::to_string))
            .collect();
        for (i, c) in calls.iter().enumerate() {
            if let Some(why) = cut.filter(|_| i + 1 == calls.len()) {
                self.emit_synthetic_tool(c, false, why, None, Some(super::cutoff::CODE), tx);
                results[i] = Some((false, why.into(), false, false));
            } else if c.function.name == ENABLE_TOOLS {
                let (ok, out, groups) = self.enable_call(&c.function.arguments, tx).await;
                self.emit_synthetic_tool(c, ok, &out, Some(serde_json::json!({ "groups": groups })), None, tx);
                results[i] = Some((ok, out, false, false));
            } else if own.contains(&c.function.name) {
                let Some(outcome) = self.context.call(&c.function.name, &c.function.arguments) else { continue };
                let (ok, out) = match outcome {
                    Ok(text) => (true, text),
                    Err(refusal) => (false, refusal),
                };
                self.emit_synthetic_tool(c, ok, &out, None, None, tx);
                results[i] = Some((ok, out, false, false));
            } else if let Some(g) = self.catalog.group_of(&c.function.name)
                && !self.groups.contains(&g)
            {
                let done = self.enable([g], tx).await;
                // Its server isn't up, so the tool isn't unknown, it is out of reach.
                if let Some((label, why)) = done.failed.first()
                    && self.catalog.get(&c.function.name).is_none()
                {
                    let out = format!("Error: not run: {label} is not available ({why})");
                    let out = self.ctx.redact(&out).text;
                    self.emit_synthetic_tool(c, false, &out, None, None, tx);
                    results[i] = Some((false, out, false, false));
                }
            }
        }
        let kept = super::pictures::Pictures::default();
        let pending: Vec<(usize, llm::ToolCall)> =
            calls.iter().cloned().enumerate().filter(|(i, _)| results[*i].is_none()).collect();
        self.ctx.size_results(self.budget(), pending.len(), self.bytes_per_token);
        for wave in partition_waves(pending, |name| self.catalog.readonly(name)) {
            match wave {
                Wave::Parallel(group) => {
                    if self.cancelled() {
                        for (i, _) in group {
                            results[i] = Some((false, "Error: interrupted by the user".into(), false, false));
                        }
                    } else if group.len() == 1 {
                        if let Some((i, c)) = group.into_iter().next() {
                            let (ok, out, verified) = self.run_one(&kept, tx, c).await;
                            results[i] = Some((ok, out, verified, false));
                        }
                    } else {
                        let outs = join_all(group.iter().map(|(_, c)| self.run_one(&kept, tx, c.clone()))).await;
                        for ((i, _), (ok, out, verified)) in group.into_iter().zip(outs) {
                            results[i] = Some((ok, out, verified, false));
                        }
                    }
                }
                Wave::Serial(i, c) => {
                    if self.cancelled() {
                        results[i] = Some((false, "Error: interrupted by the user".into(), false, false));
                        continue;
                    }
                    let watch = self.cfg.verify_edits
                        && self.catalog.kind_of(&c.function.name) == crate::tools::ToolKind::Execute;
                    let before = watch.then(|| super::workspace_diff::fingerprint(self.ctx.cwd())).flatten();
                    let (ok, out, verified) = self.run_one(&kept, tx, c).await;
                    let after = watch.then(|| super::workspace_diff::fingerprint(self.ctx.cwd())).flatten();
                    let mutated = before.is_some() && after.is_some() && before != after;
                    results[i] = Some((ok, out, verified, mutated));
                }
            }
        }
        let mut flags = Vec::with_capacity(calls.len());
        let batch: Vec<(llm::ToolCall, bool, String)> = calls
            .iter()
            .cloned()
            .zip(results)
            .map(|(c, r)| {
                let (ok, out, verified, mutated) = r.unwrap_or_else(|| (false, "Error: not run".into(), false, false));
                flags.push((verified, mutated));
                (c, ok, out)
            })
            .collect();
        let folded = dedup::dedup_tail(self.context.messages(), &batch, |name| self.catalog.readonly(name));
        let mut outcomes = Vec::with_capacity(calls.len());
        let mut messages = Vec::with_capacity(calls.len());
        for (((c, ok, _), out), (verified, mutated)) in batch.into_iter().zip(folded).zip(flags) {
            outcomes.push(super::nudge::ToolOutcome {
                kind: self.catalog.kind_of(&c.function.name),
                ok,
                verified,
                mutated,
            });
            messages.push(Message { images: kept.take(&c.id), ..Message::tool(&c.id, out) });
            self.learn.on_tool_call();
        }
        self.push_batch(messages, tx);
        self.offer_job_tool();
        outcomes
    }

    fn emit_synthetic_tool(
        &self,
        c: &llm::ToolCall,
        ok: bool,
        out: &str,
        data: Option<Value>,
        code: Option<&str>,
        tx: &Events,
    ) {
        self.journal.emit(
            Event::ToolStart { id: c.id.clone(), name: c.function.name.clone(), args: c.function.arguments.clone() },
            tx,
        );
        self.journal.emit(
            Event::ToolEnd {
                id: c.id.clone(),
                name: c.function.name.clone(),
                ok,
                output: out.to_string(),
                ms: 0,
                kind: OutputKind::Plain,
                data,
                code: code.map(str::to_string),
                images: vec![],
            },
            tx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: &str, name: &str) -> llm::ToolCall {
        llm::ToolCall {
            id: id.into(),
            kind: "function".into(),
            function: llm::FunctionCall { name: name.into(), arguments: "{}".into() },
            extra_content: None,
        }
    }

    #[test]
    fn partitions_mixed_batches_into_read_waves_around_writes() {
        let pending = vec![
            (0, call("a", "read")),
            (1, call("b", "grep")),
            (2, call("c", "edit")),
            (3, call("d", "read")),
            (4, call("e", "glob")),
        ];
        let waves = partition_waves(pending, |n| matches!(n, "read" | "grep" | "glob"));
        assert_eq!(waves.len(), 3);
        assert!(matches!(&waves[0], Wave::Parallel(g) if g.len() == 2 && g[0].0 == 0 && g[1].0 == 1));
        assert!(matches!(&waves[1], Wave::Serial(2, _)));
        assert!(matches!(&waves[2], Wave::Parallel(g) if g.len() == 2 && g[0].0 == 3 && g[1].0 == 4));
    }
}
