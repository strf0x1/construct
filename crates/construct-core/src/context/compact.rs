//! The `compact` strategy: the ADR 0013 planner behind `Context`, unchanged.
//! Old journals resume exactly as before, the `compacted` event is identical,
//! and a second strategy can land beside it without touching the loop.

use super::{COMPACT, Check, Context, Env, Fit};
use crate::compact::{self, Reason};
use crate::event::Event;
use crate::event::payload::{REFUSAL_TAIL, SummaryRefusal};
use crate::llm::{Message, Usage};
use std::time::Instant;

pub struct Compact {
    messages: Vec<Message>,
    summary_backoff: Option<SummaryBackoff>,
    /// Consecutive fork summaries that missed the cache. Two turn the fork
    /// off until the context grows enough for the cache to be rebuilt.
    fork_misses: u32,
    /// The context size at which a backed-off fork may be tried again.
    fork_skip_until: u64,
}

/// Growth-gated cooldown after a refused summary (#453): while `remaining` > 0,
/// planned summaries skip the model call and use the deterministic digest cut.
#[derive(Debug, Clone, Copy)]
struct SummaryBackoff {
    baseline: u64,
    remaining: u64,
}

impl Compact {
    pub fn new(messages: Vec<Message>) -> Self {
        Self { messages, summary_backoff: None, fork_misses: 0, fork_skip_until: 0 }
    }

    /// A fork is tried until two consecutive summaries miss; after that it
    /// waits until the context has grown past `fork_skip_until`.
    fn fork_allowed(&self, tokens_before: u64) -> bool {
        tokens_before >= self.fork_skip_until
    }

    /// Record one kept fork's outcome. A hit resets the backoff; a miss starts
    /// it after the second consecutive one, measured from the post-cut size.
    fn note_fork(&mut self, hit: bool, tokens_after: u64, budget: u64) {
        if hit {
            self.fork_misses = 0;
            self.fork_skip_until = 0;
            return;
        }
        self.fork_misses += 1;
        if self.fork_misses >= 2 {
            let cooldown = (budget / 4).max(2048);
            self.fork_skip_until = tokens_after.saturating_add(cooldown);
        }
    }

    /// Account for prompt growth since the last cut; returns whether the
    /// summarizer is still in backoff.
    fn advance_backoff(&mut self, tokens_before: u64) -> bool {
        let Some(b) = &mut self.summary_backoff else {
            return false;
        };
        let grown = tokens_before.saturating_sub(b.baseline);
        if grown >= b.remaining {
            self.summary_backoff = None;
            false
        } else {
            b.remaining -= grown;
            true
        }
    }

    /// Summarize messages `1..upto` (past any earlier summary) with the
    /// summarizer model. Its input is capped to fit the same budget; its
    /// output limit leaves room for reasoning, and a summary cut off by that
    /// limit is refused rather than kept half-written.
    /// When `fork` is set the request is the conversation's own prefix plus an
    /// instruction, so the provider serves the shared bytes from cache; the
    /// plain request is the fallback for every fork failure.
    /// The usage is returned either way: a refused summary was still paid for,
    /// and a refusal carries the reasoning that spent it (#454).
    async fn summarize(
        &self,
        env: &Env<'_>,
        upto: usize,
        budget: u64,
        fork: bool,
    ) -> (Result<String, Refused>, Usage, bool, bool) {
        let max_chars = (budget as f64 * 0.6 * env.bytes_per_token) as usize;
        let words = compact::summary_allowance(budget) * 3 / 4;
        let max_tokens = compact::summary_max_tokens(budget);
        let model = &env.cfg.compaction.model;
        let (mut usage, mut last) = (Usage::default(), None);

        let req = vec![
            Message::system(format!("{}\nKeep it under {words} words.", compact::SUMMARY_SYSTEM)),
            Message::user(compact::summary_request(&self.messages[1..upto], max_chars)),
        ];

        if fork {
            let mut msgs = self.messages[..upto].to_vec();
            msgs.push(Message::user(format!(
                "Summarize the conversation above; it is being compacted to fit the context window. \
                 The first <system-reminder> message after the system prompt is the earlier summary \
                 and the only record of work already removed; carry every fact, value, path and \
                 answer from it into yours.\n\n{}\n\nKeep it under {words} words.",
                compact::SUMMARY_SYSTEM
            )));
            // The fork re-sends history the live request already fit; the
            // summary's own output is the only new room it needs.
            if (env.size)(&msgs) + u64::from(max_tokens) <= env.budget {
                let (r, u) = env.llm.complete_fork(model, msgs, env.tools, Some(max_tokens)).await;
                let hit = u.cached_tokens > 0;
                usage.add(&u);
                if let Ok(c) = r {
                    match outcome(c) {
                        Outcome::Ok(text) => return (Ok(text), usage, true, hit),
                        Outcome::Retry(refusal) => last = refusal,
                        // A fork that trips a loop or the output limit is not
                        // worth a second try; the plain request may not.
                        Outcome::Refuse(_) => {}
                    }
                }
            }
        }
        // An empty answer is the model's flake (reasoning, then no text): one
        // more try is cheaper than losing the summary to a coarser cut.
        for _ in 0..2 {
            let (r, u) = env.llm.complete(model, req.clone(), Some(max_tokens)).await;
            let hit = u.cached_tokens > 0;
            usage.add(&u);
            let c = match r {
                Ok(c) => c,
                Err(e) => return (Err(Refused { why: e, refusal: None }), usage, false, false),
            };
            match outcome(c) {
                Outcome::Ok(text) => return (Ok(text), usage, false, hit),
                Outcome::Retry(refusal) => last = refusal,
                Outcome::Refuse(e) => return (Err(e), usage, false, false),
            }
        }
        (Err(Refused { why: "the summarizer returned nothing, twice".into(), refusal: last }), usage, false, false)
    }
}

/// What one summarizer answer was.
enum Outcome {
    /// Usable text.
    Ok(String),
    /// Empty: the model reasoned and wrote nothing, and one more try is cheap.
    Retry(Option<SummaryRefusal>),
    /// A loop or the output limit; another try wastes money.
    Refuse(Refused),
}

fn outcome(c: crate::llm::Completion) -> Outcome {
    let reasoning = c.message.reasoning.as_deref().map(refusal);
    let text = c.message.content.unwrap_or_default();
    if c.finish_reason == crate::llm::THINKING_LOOP {
        let why = format!("the summary entered a reasoning loop after {} chars", text.len());
        return Outcome::Refuse(Refused { why, refusal: reasoning });
    }
    if c.finish_reason == "length" {
        let why = format!("the summary hit the output limit after {} chars", text.len());
        return Outcome::Refuse(Refused { why, refusal: reasoning });
    }
    if !text.trim().is_empty() { Outcome::Ok(text) } else { Outcome::Retry(reasoning) }
}

/// Why a summary was not kept, and what reasoning the last attempt spent.
struct Refused {
    why: String,
    refusal: Option<SummaryRefusal>,
}

fn refusal(reasoning: &str) -> SummaryRefusal {
    SummaryRefusal {
        reasoning_chars: reasoning.chars().count() as u64,
        reasoning_tail: crate::text::tail(reasoning, REFUSAL_TAIL).to_string(),
    }
}

#[async_trait::async_trait]
impl Context for Compact {
    fn name(&self) -> &'static str {
        COMPACT
    }

    fn messages(&self) -> &[Message] {
        &self.messages
    }

    fn push(&mut self, m: Message) {
        self.messages.push(m);
    }

    fn set_system(&mut self, message: Message) -> bool {
        let recorded = matches!(self.messages.first(), Some(m) if m.role == "system");
        match self.messages.first_mut() {
            Some(first) if first.role == "system" => *first = message,
            _ => self.messages.insert(0, message),
        }
        recorded
    }

    fn replay(&mut self, e: &Event, check: Check) -> anyhow::Result<()> {
        let Event::Compacted { before, after, cut, .. } = e else {
            return Ok(());
        };
        match check {
            Check::Lenient => {
                if let Some(cut) = cut {
                    self.messages = compact::apply(std::mem::take(&mut self.messages), cut);
                }
            }
            Check::Strict => {
                let Some(cut) = cut else {
                    anyhow::bail!("compaction has no replayable cut; history is incompatible with safe restoration");
                };
                anyhow::ensure!(*before == self.messages.len(), "compaction input does not match recorded history");
                if let Some(s) = &cut.summary {
                    anyhow::ensure!(s.upto > 1 && s.upto <= self.messages.len(), "invalid saved compaction boundary");
                }
                self.messages = compact::apply(std::mem::take(&mut self.messages), cut);
                anyhow::ensure!(*after == self.messages.len(), "compaction output does not match recorded history");
            }
        }
        Ok(())
    }

    async fn fit(&mut self, env: &Env<'_>, reason: Reason) -> Fit {
        let started = Instant::now();
        let budget = env.budget;
        let target = (env.cfg.compaction.target as f64 * budget as f64) as u64;
        let Some(plan) = compact::plan(&self.messages, env.size, budget, &env.cfg.compaction, reason) else {
            return if reason == Reason::Overflow { Fit::NothingToCut } else { Fit::Unchanged };
        };
        let in_backoff = self.advance_backoff(plan.tokens_before);
        // A fork only shares a prefix with the same model on the same route.
        let same_model = env.cfg.compaction.model.trim().is_empty() || env.cfg.compaction.model == env.cfg.model;
        let fork = env.cfg.compaction.fork && env.warm && same_model && self.fork_allowed(plan.tokens_before);
        let (mut summary, mut fallback, mut summary_refusal, mut usage) = (None, None, None, Usage::default());
        let mut summary_fork = false;
        let mut summary_hit = false;
        let mut fork_attempted = false;
        let mut refused = false;
        if let Some(upto) = plan.upto {
            if in_backoff {
                let remaining = self.summary_backoff.map_or(0, |b| b.remaining);
                fallback = Some(format!("summary backoff ({remaining} tokens of growth remaining)"));
            } else {
                fork_attempted = fork;
                let (r, u, forked, hit) = self.summarize(env, upto, budget, fork).await;
                usage = u;
                summary_fork = forked;
                summary_hit = hit;
                match r {
                    Ok(text) => summary = Some(text),
                    Err(e) => {
                        refused = true;
                        (fallback, summary_refusal) = (Some(e.why), e.refusal);
                    }
                }
            }
        }
        let (cut, mode) = if let Some(text) = summary {
            (plan.cut(Some(text)), "summarize")
        } else if plan.upto.is_some() {
            match compact::digest_cut(
                &self.messages,
                &plan.elide,
                env.size,
                budget,
                &env.cfg.compaction,
                env.bytes_per_token,
            ) {
                Some(cut) => (cut, "digest"),
                None => (plan.cut(None), "elide"),
            }
        } else {
            (plan.cut(None), "elide")
        };
        if cut.summary.is_none() && cut.elide.is_empty() {
            return Fit::Failed(fallback.unwrap_or_default());
        }
        let before = self.messages.len();
        self.messages = compact::apply(std::mem::take(&mut self.messages), &cut);
        let tokens_after = (env.size)(&self.messages);
        if fork_attempted {
            self.note_fork(summary_fork && summary_hit, tokens_after, env.budget);
        }
        if refused {
            let gap =
                ((env.cfg.compaction.threshold - env.cfg.compaction.target).max(0.0) as f64 * budget as f64) as u64;
            self.summary_backoff = (gap > 0).then_some(SummaryBackoff { baseline: tokens_after, remaining: gap });
        } else if let Some(b) = &mut self.summary_backoff {
            b.baseline = tokens_after;
        }
        Fit::Changed(Box::new(Event::Compacted {
            before,
            after: self.messages.len(),
            mode: mode.into(),
            reason: plan.reason.label().into(),
            tokens_before: plan.tokens_before,
            tokens_after,
            budget,
            reached: tokens_after <= target,
            ms: started.elapsed().as_millis() as u64,
            summary_prompt: usage.prompt_tokens,
            summary_completion: usage.completion_tokens,
            summary_cached: usage.cached_tokens,
            summary_fork,
            summary_hit,
            summary_cost: usage.cost,
            fallback,
            summary_refusal,
            cut: Some(cut),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compact::apply;
    use crate::config::Config;
    use crate::context::Complete;
    use crate::llm::Completion;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Fake {
        reply: Result<String, String>,
        finish_reason: String,
        reasoning: Option<String>,
        calls: AtomicUsize,
    }

    impl Fake {
        fn new(reply: Result<&str, &str>) -> Self {
            Self {
                reply: reply.map(str::to_string).map_err(str::to_string),
                finish_reason: "stop".into(),
                reasoning: None,
                calls: AtomicUsize::new(0),
            }
        }

        fn length_refusal(text: &str, reasoning: &str) -> Self {
            Self {
                reply: Ok(text.into()),
                finish_reason: "length".into(),
                reasoning: Some(reasoning.into()),
                calls: AtomicUsize::new(0),
            }
        }
    }

    #[async_trait::async_trait]
    impl Complete for Fake {
        async fn complete(
            &self,
            _model: &str,
            _messages: Vec<Message>,
            _max_tokens: Option<u32>,
        ) -> (Result<Completion, String>, Usage) {
            self.calls.fetch_add(1, Ordering::SeqCst);
            match &self.reply {
                Ok(text) => (
                    Ok(Completion {
                        message: Message {
                            reasoning: self.reasoning.clone(),
                            ..Message::text("assistant", text.clone())
                        },
                        usage: Usage::default(),
                        finish_reason: self.finish_reason.clone(),
                    }),
                    Usage::default(),
                ),
                Err(e) => (Err(e.clone()), Usage::default()),
            }
        }
    }

    fn cfg() -> Config {
        Config::default()
    }

    fn size(messages: &[Message]) -> u64 {
        messages.iter().filter_map(|m| m.content.as_deref()).map(|c| c.len() as u64).sum()
    }

    /// Three rounds: an assistant answer, then its tool result.
    fn rounds(result_chars: &[usize], answer_chars: usize) -> Vec<Message> {
        let mut messages = vec![Message::system("system"), Message::user("request")];
        for (i, n) in result_chars.iter().enumerate() {
            messages.push(Message::text("assistant", "a".repeat(answer_chars)));
            messages.push(Message::tool(&format!("call-{i}"), "x".repeat(*n)));
        }
        messages
    }

    fn budget() -> u64 {
        1000
    }

    #[tokio::test]
    async fn big_old_results_elide_and_the_view_is_apply_of_the_recorded_cut() {
        let cfg = cfg();
        let fake = Fake::new(Ok("unused"));
        let mut strategy = Compact::new(rounds(&[2000, 2000, 2000], 10));
        let before = strategy.messages().to_vec();
        let fit = strategy
            .fit(
                &Env {
                    size: &size,
                    budget: budget(),
                    bytes_per_token: 4.0,
                    cfg: &cfg,
                    llm: &fake,
                    tools: &[],
                    warm: false,
                },
                Reason::Threshold,
            )
            .await;
        let cut = match fit {
            Fit::Changed(event) => match *event {
                Event::Compacted { mode, cut: Some(cut), .. } => {
                    assert_eq!(mode, "elide");
                    cut
                }
                other => panic!("expected an elide cut, got {other:?}"),
            },
            other => panic!("expected an elide cut, got {other:?}"),
        };
        assert_eq!(fake.calls.load(Ordering::SeqCst), 0, "eliding never calls the summarizer");
        assert_eq!(strategy.messages(), apply(before, &cut).as_slice());
    }

    #[tokio::test]
    async fn small_results_summarize_older_rounds() {
        let cfg = cfg();
        let fake = Fake::new(Ok("the summary"));
        let mut strategy = Compact::new(rounds(&[10, 10, 10], 2000));
        let before = strategy.messages().to_vec();
        let fit = strategy
            .fit(
                &Env {
                    size: &size,
                    budget: budget(),
                    bytes_per_token: 4.0,
                    cfg: &cfg,
                    llm: &fake,
                    tools: &[],
                    warm: false,
                },
                Reason::Threshold,
            )
            .await;
        let cut = match fit {
            Fit::Changed(event) => match *event {
                Event::Compacted { mode, cut: Some(cut), .. } => {
                    assert_eq!(mode, "summarize");
                    cut
                }
                other => panic!("expected a summary cut, got {other:?}"),
            },
            other => panic!("expected a summary cut, got {other:?}"),
        };
        assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
        assert_eq!(strategy.messages(), apply(before, &cut).as_slice());
        assert!(strategy.messages()[1].content.as_deref().is_some_and(|c| c.contains("the summary")));
    }

    #[tokio::test]
    async fn under_the_threshold_nothing_changes_and_nothing_is_asked() {
        let cfg = cfg();
        let fake = Fake::new(Ok("unused"));
        let messages = vec![Message::system("system"), Message::user("short")];
        let mut strategy = Compact::new(messages.clone());
        let fit = strategy
            .fit(
                &Env {
                    size: &size,
                    budget: 100_000,
                    bytes_per_token: 4.0,
                    cfg: &cfg,
                    llm: &fake,
                    tools: &[],
                    warm: false,
                },
                Reason::Threshold,
            )
            .await;
        assert!(matches!(fit, Fit::Unchanged), "{fit:?}");
        assert_eq!(strategy.messages(), messages.as_slice());
        assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn an_overflow_with_nothing_to_cut_says_so() {
        let cfg = cfg();
        let fake = Fake::new(Ok("unused"));
        let mut strategy = Compact::new(vec![Message::system("system"), Message::user("short")]);
        let fit = strategy
            .fit(
                &Env {
                    size: &size,
                    budget: budget(),
                    bytes_per_token: 4.0,
                    cfg: &cfg,
                    llm: &fake,
                    tools: &[],
                    warm: false,
                },
                Reason::Overflow,
            )
            .await;
        assert!(matches!(fit, Fit::NothingToCut), "{fit:?}");
        assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
    }

    fn compacted(before: usize, after: usize, cut: Option<compact::Cut>) -> Event {
        serde_json::from_value(serde_json::json!({
            "event": "compacted",
            "before": before,
            "after": after,
            "cut": cut,
        }))
        .expect("a compacted event")
    }

    #[test]
    fn replay_applies_each_cut_where_it_happened() {
        let first = vec![
            Message::system("system"),
            Message::user("one"),
            Message::text("assistant", "answer one"),
            Message::tool("call-1", "x".repeat(700)),
        ];
        let elide = compact::Cut { elide: vec!["call-1".into()], summary: None };
        let after_elide = apply(first.clone(), &elide);
        let summarize = compact::Cut {
            elide: vec![],
            summary: Some(compact::Summary { upto: 3, text: "earlier rounds".into(), request: None }),
        };
        let mut middle = after_elide.clone();
        middle.push(Message::user("two"));
        middle.push(Message::text("assistant", "answer two"));
        let expected = apply(middle.clone(), &summarize);

        let events = [
            Event::for_message(Message::system("system")),
            Event::for_message(Message::user("one")),
            Event::for_message(Message::text("assistant", "answer one")),
            Event::for_message(Message::tool("call-1", "x".repeat(700))),
            compacted(first.len(), after_elide.len(), Some(elide)),
            Event::for_message(Message::user("two")),
            Event::for_message(Message::text("assistant", "answer two")),
            compacted(middle.len(), expected.len(), Some(summarize)),
        ];
        let ctx = crate::context::replay(events.iter(), Check::Lenient).expect("a lenient replay");
        assert_eq!(ctx.messages(), expected.as_slice());
    }

    #[test]
    fn strict_replay_refuses_a_cut_less_compaction_and_lenient_skips_it() {
        let events = [
            Event::for_message(Message::system("system")),
            compacted(1, 1, None),
            Event::for_message(Message::user("hi")),
        ];
        let ctx = crate::context::replay(events.iter(), Check::Lenient).expect("a lenient replay");
        let expected = vec![Message::system("system"), Message::user("hi")];
        assert_eq!(ctx.messages(), expected.as_slice());
        let err = match crate::context::replay(events.iter(), Check::Strict) {
            Ok(_) => panic!("strict must refuse a cut-less compaction"),
            Err(e) => e.to_string(),
        };
        assert_eq!(err, "compaction has no replayable cut; history is incompatible with safe restoration");
    }

    #[test]
    fn strict_replay_refuses_a_cut_that_does_not_match_the_history() {
        let events = [
            Event::for_message(Message::system("system")),
            compacted(7, 1, Some(compact::Cut { elide: vec![], summary: None })),
        ];
        let err = match crate::context::replay(events.iter(), Check::Strict) {
            Ok(_) => panic!("strict must refuse a mismatched compaction"),
            Err(e) => e.to_string(),
        };
        assert_eq!(err, "compaction input does not match recorded history");
    }

    #[test]
    fn strategy_of_treats_an_empty_head_as_compact() {
        let manifest = crate::manifest::Manifest::foreign(&cfg());
        let head = Event::Head {
            id: "s".into(),
            harness: "construct".into(),
            version: "test".into(),
            cwd: "/".into(),
            model: "m".into(),
            manifest,
            parent_session: None,
            parent_call_id: None,
            origin: None,
        };
        assert_eq!(crate::context::strategy_of([&head]), COMPACT);
        assert_eq!(crate::context::strategy_of(std::iter::empty()), COMPACT);
    }

    #[tokio::test]
    async fn a_failed_summarizer_falls_back_to_a_mechanical_digest_and_replays_strictly() {
        let cfg = cfg();
        let fake = Fake::new(Err("the provider said no"));
        let initial = rounds(&[10, 10, 10], 2000);
        let mut strategy = Compact::new(initial.clone());
        let fit = strategy
            .fit(
                &Env {
                    size: &size,
                    budget: budget(),
                    bytes_per_token: 4.0,
                    cfg: &cfg,
                    llm: &fake,
                    tools: &[],
                    warm: false,
                },
                Reason::Threshold,
            )
            .await;
        let event = match fit {
            Fit::Changed(event) => *event,
            other => panic!("expected a digest cut, got {other:?}"),
        };
        let Event::Compacted { ref mode, ref fallback, cut: Some(ref cut), .. } = event else {
            panic!("expected a compacted event, got {event:?}");
        };
        assert_eq!(mode, "digest");
        assert_eq!(fallback.as_deref(), Some("the provider said no"));
        assert!(cut.summary.is_some());
        assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
        assert_eq!(strategy.messages(), apply(initial.clone(), cut).as_slice());

        let mut events: Vec<Event> = initial.into_iter().map(Event::for_message).collect();
        events.push(event);
        let replayed = crate::context::replay(events.iter(), Check::Strict).expect("strict replay of digest cut");
        assert_eq!(replayed.messages(), strategy.messages());
    }

    #[tokio::test]
    async fn a_refused_summary_reaches_target_and_keeps_summary_refusal() {
        let cfg = cfg();
        let reasoning = format!("{}LOOP-END", "thinking ".repeat(400));
        let fake = Fake::length_refusal("", &reasoning);
        let mut strategy = Compact::new(rounds(&[10; 10], 900));
        let fit = strategy
            .fit(
                &Env {
                    size: &size,
                    budget: 10_000,
                    bytes_per_token: 1.0,
                    cfg: &cfg,
                    llm: &fake,
                    tools: &[],
                    warm: false,
                },
                Reason::Threshold,
            )
            .await;
        let Fit::Changed(event) = fit else {
            panic!("expected a digest cut, got {fit:?}");
        };
        let Event::Compacted { mode, reached, fallback, summary_refusal, tokens_after, .. } = *event else {
            panic!("expected compacted, got {event:?}");
        };
        assert_eq!(mode, "digest");
        assert!(reached, "deterministic cut must reach target: tokens_after={tokens_after}");
        assert!(fallback.as_deref().is_some_and(|f| f.contains("hit the output limit after 0 chars")));
        let r = summary_refusal.expect("summary_refusal preserved on digest fallback");
        assert!(r.reasoning_tail.ends_with("LOOP-END"));
        assert_eq!(fake.calls.load(Ordering::SeqCst), 1, "no retry after length refusal");
    }

    #[tokio::test]
    async fn summary_backoff_skips_the_model_until_context_grows_by_threshold_minus_target() {
        let cfg = cfg();
        let refusing = Fake::length_refusal("", "loop");
        let mut msgs = vec![Message::system("system"), Message::user("request")];
        for i in 0..4 {
            msgs.push(Message::text("assistant", "a".repeat(900)));
            msgs.push(Message::tool(&format!("old-{i}"), "ok"));
        }
        msgs.push(Message::text("assistant", "b".repeat(5_600)));
        msgs.push(Message::tool("cur", "ok"));
        let mut strategy = Compact::new(msgs);

        let fit1 = strategy
            .fit(
                &Env {
                    size: &size,
                    budget: 10_000,
                    bytes_per_token: 1.0,
                    cfg: &cfg,
                    llm: &refusing,
                    tools: &[],
                    warm: false,
                },
                Reason::Threshold,
            )
            .await;
        assert!(matches!(fit1, Fit::Changed(_)));
        assert_eq!(refusing.calls.load(Ordering::SeqCst), 1);

        strategy.push(Message::text("assistant", "c".repeat(1_500)));
        strategy.push(Message::tool("next-1", "ok"));
        let fit2 = strategy
            .fit(
                &Env {
                    size: &size,
                    budget: 10_000,
                    bytes_per_token: 1.0,
                    cfg: &cfg,
                    llm: &refusing,
                    tools: &[],
                    warm: false,
                },
                Reason::Threshold,
            )
            .await;
        let Fit::Changed(ev2) = fit2 else { panic!("expected digest cut in backoff, got {fit2:?}") };
        let Event::Compacted { mode, fallback, .. } = *ev2 else { panic!("expected compacted") };
        assert_eq!(mode, "digest");
        assert!(fallback.as_deref().is_some_and(|f| f.contains("summary backoff")), "{fallback:?}");
        assert_eq!(refusing.calls.load(Ordering::SeqCst), 1, "backoff skipped the model call");

        let working = Fake::new(Ok("## Goal\nFresh summary"));
        for i in 0..6 {
            strategy.push(Message::text("assistant", "d".repeat(1_000)));
            strategy.push(Message::tool(&format!("more-{i}"), "ok"));
        }
        let fit3 = strategy
            .fit(
                &Env {
                    size: &size,
                    budget: 10_000,
                    bytes_per_token: 1.0,
                    cfg: &cfg,
                    llm: &working,
                    tools: &[],
                    warm: false,
                },
                Reason::Threshold,
            )
            .await;
        let Fit::Changed(ev3) = fit3 else { panic!("expected summary cut after backoff, got {fit3:?}") };
        let Event::Compacted { mode, fallback, .. } = *ev3 else { panic!("expected compacted") };
        assert_eq!(mode, "summarize");
        assert_eq!(fallback, None);
        assert_eq!(working.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn set_system_replaces_a_recorded_prompt_or_inserts_one() {
        let mut recorded = Compact::new(vec![Message::system("old"), Message::user("hi")]);
        assert!(recorded.set_system(Message::system("new")));
        assert_eq!(recorded.messages()[0].content.as_deref(), Some("new"));
        assert_eq!(recorded.messages().len(), 2);

        let mut fresh = Compact::new(vec![Message::user("hi")]);
        assert!(!fresh.set_system(Message::system("new")));
        assert_eq!(fresh.messages()[0].content.as_deref(), Some("new"));
        assert_eq!(fresh.messages().len(), 2);
    }

    /// Records which of the two request shapes the summarizer used, and what a
    /// fork sent.
    #[derive(Default)]
    struct ForkFake {
        fork: AtomicUsize,
        plain: AtomicUsize,
        seen: Mutex<Option<(Vec<Message>, Vec<serde_json::Value>)>>,
        fail_fork: bool,
    }

    #[async_trait::async_trait]
    impl Complete for ForkFake {
        async fn complete(&self, _: &str, _: Vec<Message>, _: Option<u32>) -> (Result<Completion, String>, Usage) {
            self.plain.fetch_add(1, Ordering::SeqCst);
            let c = Completion {
                message: Message::text("assistant", "plain summary"),
                usage: Usage::default(),
                finish_reason: "stop".into(),
            };
            (Ok(c), Usage::default())
        }

        async fn complete_fork(
            &self,
            _: &str,
            msgs: Vec<Message>,
            tools: &[serde_json::Value],
            _: Option<u32>,
        ) -> (Result<Completion, String>, Usage) {
            self.fork.fetch_add(1, Ordering::SeqCst);
            *self.seen.lock().unwrap() = Some((msgs, tools.to_vec()));
            if self.fail_fork {
                return (Err("the provider rejected the fork".into()), Usage::default());
            }
            let c = Completion {
                message: Message::text("assistant", "fork summary"),
                usage: Usage::default(),
                finish_reason: "stop".into(),
            };
            (Ok(c), Usage::default())
        }
    }

    fn fork_env<'a>(cfg: &'a Config, fake: &'a ForkFake, tools: &'a [serde_json::Value]) -> Env<'a> {
        Env { size: &size, budget: 10_000, bytes_per_token: 1.0, cfg, llm: fake, tools, warm: true }
    }

    #[tokio::test]
    async fn a_fork_sends_the_live_prefix_and_tools_then_keeps_its_answer() {
        let mut cfg = Config::default();
        cfg.compaction.fork = true;
        let fake = ForkFake::default();
        let tools = vec![serde_json::json!({ "type": "function", "function": { "name": "shell" } })];
        let mut strategy = Compact::new(rounds(&[10, 10, 10], 2400));
        let before = strategy.messages().to_vec();

        let fit = strategy.fit(&fork_env(&cfg, &fake, &tools), Reason::Threshold).await;
        let Fit::Changed(event) = fit else { panic!("expected a summary cut, got {fit:?}") };
        let Event::Compacted { mode, cut: Some(cut), summary_fork, .. } = *event else {
            panic!("expected a compacted cut")
        };
        assert_eq!(mode, "summarize");
        assert!(summary_fork, "the kept summary came from the fork");

        assert_eq!(fake.fork.load(Ordering::SeqCst), 1, "the fork is the first shape tried");
        assert_eq!(fake.plain.load(Ordering::SeqCst), 0, "a working fork never falls back");
        let (msgs, seen_tools) = fake.seen.lock().unwrap().clone().expect("the fork was recorded");
        assert_eq!(seen_tools, tools, "the live tools go with the fork");
        assert_eq!(msgs[0].role, "system");
        assert_eq!(msgs[0].content.as_deref(), before[0].content.as_deref(), "the live system prompt");
        assert_eq!(
            &msgs[..msgs.len() - 1],
            &before[..msgs.len() - 1],
            "every message before the instruction is verbatim"
        );
        let instruction = msgs.last().unwrap().content.as_deref().unwrap();
        assert!(instruction.contains("Summarize the conversation above"), "{instruction}");
        assert!(instruction.contains("earlier summary"), "{instruction}");
        assert!(strategy.messages()[1].content.as_deref().is_some_and(|c| c.contains("fork summary")));
        assert!(cut.summary.is_some());
    }

    #[test]
    fn a_fork_backoff_needs_two_misses_and_resets_on_a_hit() {
        let mut strategy = Compact::new(vec![]);
        assert!(strategy.fork_allowed(0));
        strategy.note_fork(false, 100, 10_000);
        assert_eq!(strategy.fork_misses, 1);
        assert!(strategy.fork_allowed(101), "one miss does not back off");
        strategy.note_fork(false, 100, 10_000);
        assert_eq!(strategy.fork_misses, 2);
        assert!(!strategy.fork_allowed(100 + 2_500 - 1), "two misses wait for growth");
        assert!(strategy.fork_allowed(100 + 2_500));
        strategy.note_fork(true, 100, 10_000);
        assert_eq!(strategy.fork_misses, 0);
        assert_eq!(strategy.fork_skip_until, 0);
        assert!(strategy.fork_allowed(0), "a hit resets the backoff");
    }

    #[tokio::test]
    async fn a_fork_is_skipped_when_the_flag_cache_or_model_does_not_match() {
        // The debug switch can turn the automatic policy off.
        let mut cfg = Config::default();
        cfg.compaction.fork = false;
        let fake = ForkFake::default();
        let mut strategy = Compact::new(rounds(&[10, 10, 10], 2400));
        strategy.fit(&fork_env(&cfg, &fake, &[]), Reason::Threshold).await;
        assert_eq!((fake.fork.load(Ordering::SeqCst), fake.plain.load(Ordering::SeqCst)), (0, 1));

        // On, but the cache is cold.
        let mut cfg = Config::default();
        cfg.compaction.fork = true;
        let fake = ForkFake::default();
        let mut e = fork_env(&cfg, &fake, &[]);
        e.warm = false;
        let mut strategy = Compact::new(rounds(&[10, 10, 10], 2400));
        strategy.fit(&e, Reason::Threshold).await;
        assert_eq!((fake.fork.load(Ordering::SeqCst), fake.plain.load(Ordering::SeqCst)), (0, 1));

        // On and warm, but the summarizer is a different model.
        let mut cfg = Config::default();
        cfg.compaction.fork = true;
        cfg.compaction.model = "other/model".into();
        let fake = ForkFake::default();
        let mut strategy = Compact::new(rounds(&[10, 10, 10], 2400));
        strategy.fit(&fork_env(&cfg, &fake, &[]), Reason::Threshold).await;
        assert_eq!((fake.fork.load(Ordering::SeqCst), fake.plain.load(Ordering::SeqCst)), (0, 1));
    }

    #[tokio::test]
    async fn a_failed_fork_falls_back_to_the_plain_request() {
        let mut cfg = Config::default();
        cfg.compaction.fork = true;
        let fake = ForkFake { fail_fork: true, ..ForkFake::default() };
        let mut strategy = Compact::new(rounds(&[10, 10, 10], 2400));

        let fit = strategy.fit(&fork_env(&cfg, &fake, &[]), Reason::Threshold).await;
        let Fit::Changed(event) = fit else { panic!("expected a summary cut, got {fit:?}") };
        let Event::Compacted { mode, cut: Some(cut), summary_fork, .. } = *event else {
            panic!("expected a compacted cut")
        };
        assert_eq!(mode, "summarize");
        assert!(!summary_fork, "the fallback summary is not a fork");
        assert_eq!(fake.fork.load(Ordering::SeqCst), 1);
        assert_eq!(fake.plain.load(Ordering::SeqCst), 1, "one plain attempt after the failed fork");
        assert!(strategy.messages()[1].content.as_deref().is_some_and(|c| c.contains("plain summary")));
        assert!(cut.summary.is_some());
    }
}
