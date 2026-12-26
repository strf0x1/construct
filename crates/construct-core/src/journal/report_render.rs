//! Markdown rendering of a [`UsageReport`]: spend by model, cache, repeated
//! tool calls and sequences, and last-request context composition.

use super::report::UsageReport;

impl UsageReport {
    pub fn render(&self) -> String {
        let mut out = String::from("## Spend by model\n");
        for m in &self.by_model {
            out.push_str(&format!(
                "- {}: {} requests, {} prompt tokens ({} cached, {:.0}%), {} cache-write, {} completion tokens",
                m.model,
                m.requests,
                m.prompt_tokens,
                m.cached_tokens,
                m.cached_share * 100.0,
                m.cache_write_tokens,
                m.completion_tokens
            ));
            if let Some(c) = m.cost {
                out.push_str(&format!(", cost {c}"));
            }
            out.push('\n');
        }
        if self.summary_calls > 0 {
            out.push_str(&format!(
                "- compaction side calls: {} ({} prompt, {} completion tokens",
                self.summary_calls, self.summary_prompt_tokens, self.summary_completion_tokens
            ));
            if let Some(c) = self.summary_cost {
                out.push_str(&format!(", cost {c}"));
            }
            out.push_str(")\n");
        }
        out.push_str("## Cache\n");
        out.push_str(&format!(
            "- overall hit {:.0}% ({} cached of {} prompt tokens over {} requests)\n",
            self.cache.overall_share * 100.0,
            self.cache.cached_tokens,
            self.cache.prompt_tokens,
            self.cache.requests
        ));
        if self.cache.drops.is_empty() {
            out.push_str("- drops: none\n");
        } else {
            for d in &self.cache.drops {
                out.push_str(&format!(
                    "- drop at call {} (seq {}): {} {:.0}% -> {:.0}% ({} cached of {} prompt tokens)\n",
                    d.call_index,
                    d.seq,
                    d.model,
                    d.prev_share * 100.0,
                    d.share * 100.0,
                    d.cached_tokens,
                    d.prompt_tokens
                ));
            }
        }
        out.push_str("## Repeated tool calls\n");
        if self.repeated_calls.is_empty() {
            out.push_str("- none\n");
        } else {
            for r in &self.repeated_calls {
                out.push_str(&format!("- {} {} ({}x)\n", r.tool, r.args, r.count));
            }
        }
        out.push_str("## Recurring sequences\n");
        if self.repeated_sequences.is_empty() {
            out.push_str("- none\n");
        } else {
            for s in &self.repeated_sequences {
                out.push_str(&format!("- {} ({}x)\n", s.tools.join(" -> "), s.count));
            }
        }
        out.push_str("## Context composition (last request)\n");
        out.push_str(&format!(
            "- total request bytes: {}\n",
            self.context.last_request_bytes.map(|b| b.to_string()).unwrap_or_else(|| "unknown".into())
        ));
        out.push_str(&format!(
            "- n_tools: {}\n",
            self.context.n_tools.map(|n| n.to_string()).unwrap_or_else(|| "unknown".into())
        ));
        out.push_str(&format!("- system: {} bytes, summaries: {} bytes, history: {} bytes, tool results: {} bytes, estimated tools+overhead: {} bytes\n",
            self.context.system_bytes, self.context.summary_bytes, self.context.history_bytes, self.context.tool_result_bytes,
            self.context.tools_estimated_bytes.map(|b| b.to_string()).unwrap_or_else(|| "unknown".into())));
        out
    }
}
