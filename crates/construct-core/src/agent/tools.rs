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
use crate::tools::{Call, ENABLE_TOOLS, Group, OutputKind};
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
    /// tools (operator tool scripts, #417) reloaded until the surface is frozen.
    pub(super) fn tools_turn_began(&mut self, tx: &Events) {
        self.ctx.turn_began();
        if self.frozen_tool_defs.is_some() {
            return;
        }
        for n in self.catalog.refresh_live() {
            self.journal.emit(Event::Note { class: n.class, kind: n.kind, detail: n.detail, count: 1 }, tx);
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

    /// Run `calls` and push one tool message per call. Returns `(ToolKind, ok)`
    /// for each call so the turn loop can track unverified edits without naming tools.
    pub(super) async fn run_tools(
        &mut self,
        calls: &[llm::ToolCall],
        tx: &Events,
    ) -> Vec<(crate::tools::ToolKind, bool)> {
        // Model-facing switches first: they change state, not the world.
        // Each slot is `(ok, text)` for what the model gets back.
        let mut results: Vec<Option<(bool, String)>> = vec![None; calls.len()];
        let own: Vec<String> = self
            .context
            .tools()
            .iter()
            .filter_map(|d| d.pointer("/function/name").and_then(Value::as_str).map(str::to_string))
            .collect();
        for (i, c) in calls.iter().enumerate() {
            if c.function.name == ENABLE_TOOLS {
                let v: Value =
                    crate::tools::repair::parse_args(&c.function.arguments).map(|(v, _)| v).unwrap_or_default();
                let want: Vec<Group> = v["groups"]
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_str).filter_map(Group::parse).collect())
                    .unwrap_or_default();
                let labels = self.enable(want, tx).await;
                let (out, groups) = self.enable_result(labels);
                self.journal.emit(
                    Event::ToolStart {
                        id: c.id.clone(),
                        name: c.function.name.clone(),
                        args: c.function.arguments.clone(),
                    },
                    tx,
                );
                self.journal.emit(
                    Event::ToolEnd {
                        id: c.id.clone(),
                        name: c.function.name.clone(),
                        ok: true,
                        output: out.clone(),
                        ms: 0,
                        kind: OutputKind::Plain,
                        data: Some(serde_json::json!({ "groups": groups })),
                        code: None,
                        images: vec![],
                    },
                    tx,
                );
                results[i] = Some((true, out));
            } else if own.contains(&c.function.name) {
                let Some(outcome) = self.context.call(&c.function.name, &c.function.arguments) else {
                    continue;
                };
                let (ok, out) = match outcome {
                    Ok(text) => (true, text),
                    Err(refusal) => (false, refusal),
                };
                self.journal.emit(
                    Event::ToolStart {
                        id: c.id.clone(),
                        name: c.function.name.clone(),
                        args: c.function.arguments.clone(),
                    },
                    tx,
                );
                self.journal.emit(
                    Event::ToolEnd {
                        id: c.id.clone(),
                        name: c.function.name.clone(),
                        ok,
                        output: out.clone(),
                        ms: 0,
                        kind: OutputKind::Plain,
                        data: None,
                        code: None,
                        images: vec![],
                    },
                    tx,
                );
                results[i] = Some((ok, out));
            } else if let Some(g) = self.catalog.group_of(&c.function.name) {
                // The model called a tool it wasn't shown: honour it and keep the group on.
                if !self.groups.contains(&g) {
                    self.enable([g], tx).await;
                }
            }
        }
        let ctx = self.ctx.clone();
        let boundary = self.boundary.clone();
        let catalog = self.catalog.clone();
        let journal = self.journal.clone();
        let (kept, blobs) = (&super::pictures::Pictures::default(), &self.blobs);
        let run = |c: llm::ToolCall| {
            let ctx = ctx.clone();
            let boundary = boundary.clone();
            let catalog = catalog.clone();
            let journal = journal.clone();
            let tx = tx.clone();
            async move {
                journal.emit(
                    Event::ToolStart {
                        id: c.id.clone(),
                        name: c.function.name.clone(),
                        args: c.function.arguments.clone(),
                    },
                    &tx,
                );
                // Attribution is by time: the cursor before the call, the
                // gateway's events after it.
                let before = deck::before_tool(boundary.as_ref()).await;
                let t = Instant::now();
                let call = Call::new(&c.id, journal.clone(), tx.clone()).with_catalog(catalog.clone());
                let r = catalog.call_from_model(&ctx, &call, &c.function.name, &c.function.arguments).await;
                let ms = t.elapsed().as_millis() as u64;
                let (ok, mut out, kind, mut data, code, images) = match r {
                    Ok(o) => (true, o.text, o.kind, o.data, None, o.images),
                    Err(e) => {
                        let data = e.data.map(|d| *d);
                        (false, format!("Error: {}", e.message), e.kind, data, Some(e.code.to_string()), vec![])
                    }
                };
                deck::after_tool(boundary.as_ref(), before, &mut out).await;
                let scrubbed = ctx.redact(&out);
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
                    journal.emit(
                        Event::Note {
                            class: "sandbox".into(),
                            kind: "secret_redacted".into(),
                            detail: format!(
                                "{}: redacted {} secret{}",
                                c.function.name,
                                scrubbed.count,
                                if scrubbed.count == 1 { "" } else { "s" }
                            ),
                            count: scrubbed.count as u32,
                        },
                        &tx,
                    );
                }
                // The bytes go to the blob store first, so the event can carry
                // the references an ACP client shows with the call.
                let images = kept.keep(blobs, &c.id, images, &journal, &tx);
                // What scorers read back from the journal: codes and data,
                // never the prose.
                journal.emit(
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
                    &tx,
                );
                (ok, out)
            }
        };
        let pending: Vec<(usize, llm::ToolCall)> =
            calls.iter().cloned().enumerate().filter(|(i, _)| results[*i].is_none()).collect();
        self.ctx.size_results(self.budget(), pending.len(), self.bytes_per_token);
        let waves = partition_waves(pending, |name| self.catalog.readonly(name));
        for wave in waves {
            match wave {
                Wave::Parallel(group) => {
                    if self.cancelled() {
                        for (i, _) in group {
                            results[i] = Some((false, "Error: interrupted by the user".into()));
                        }
                        continue;
                    }
                    if group.len() == 1 {
                        if let Some((i, c)) = group.into_iter().next() {
                            results[i] = Some(run(c).await);
                        }
                    } else {
                        let outs = join_all(group.iter().map(|(_, c)| run(c.clone()))).await;
                        for ((i, _), o) in group.into_iter().zip(outs) {
                            results[i] = Some(o);
                        }
                    }
                }
                Wave::Serial(i, c) => {
                    if self.cancelled() {
                        results[i] = Some((false, "Error: interrupted by the user".into()));
                        continue;
                    }
                    results[i] = Some(run(c).await);
                }
            }
        }
        let batch: Vec<(llm::ToolCall, bool, String)> = calls
            .iter()
            .cloned()
            .zip(results)
            .map(|(c, r)| {
                let (ok, out) = r.unwrap_or_else(|| (false, "Error: not run".into()));
                (c, ok, out)
            })
            .collect();
        let folded = dedup::dedup_tail(self.context.messages(), &batch, |name| self.catalog.readonly(name));
        let mut outcomes = Vec::with_capacity(calls.len());
        let mut messages = Vec::with_capacity(calls.len());
        for ((c, ok, _), out) in batch.into_iter().zip(folded) {
            outcomes.push((self.catalog.kind_of(&c.function.name), ok));
            messages.push(Message { images: kept.take(&c.id), ..Message::tool(&c.id, out) });
            self.learn.on_tool_call();
        }
        // All tool messages for this turn are ready now: one journal commit
        // makes them durable before any of them is sent (ADR 0034, #248).
        self.push_batch(messages, tx);
        self.offer_job_tool();
        outcomes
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
