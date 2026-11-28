//! Counting model calls against a [`Budget`] over a sliding window (#418):
//! the hub keeps one [`Meter`] per peer for its proxied calls, and a process
//! keeps one for its own calls when `[budget]` is set.
//!
//! The design choice: a call counts when it is let through, before anything
//! goes upstream, and its tokens and cost are added when it ends. So calls in
//! flight at once all count toward `requests`, and a refusal never costs a
//! provider call. Nothing is persisted: a restart starts a fresh window,
//! which errs towards letting calls through, never towards refusing them.

use crate::config::Budget;
use std::collections::VecDeque;
use std::fmt;
use std::sync::Mutex;

/// The structured error code a budget refusal carries, so a client knows not
/// to retry it (`llm::Client`).
pub const SPENT_CODE: &str = "budget_exceeded";

/// One budget's calls in its window.
#[derive(Debug, Default)]
pub struct Meter {
    next: u64,
    calls: VecDeque<Call>,
}

#[derive(Debug)]
struct Call {
    seq: u64,
    /// Unix seconds when it was let through.
    at: u64,
    tokens: u64,
    usd: f64,
}

/// The ceilings a budget may set, in the order they are checked.
#[derive(Clone, Copy)]
enum Ceiling {
    Requests,
    Tokens,
    Usd,
}

impl Ceiling {
    /// `calls` already fill what `b` allows of this ceiling.
    fn reached(self, b: &Budget, calls: &[&Call]) -> bool {
        match self {
            Self::Requests => b.requests.is_some_and(|n| calls.len() as u64 >= n),
            Self::Tokens => b.tokens.is_some_and(|n| calls.iter().map(|c| c.tokens).sum::<u64>() >= n),
            Self::Usd => b.usd.is_some_and(|n| calls.iter().map(|c| c.usd).sum::<f64>() >= n),
        }
    }

    /// The ceiling in words.
    fn limit(self, b: &Budget) -> String {
        match self {
            Self::Requests => format!("{} requests", b.requests.unwrap_or(0)),
            Self::Tokens => format!("{} tokens", b.tokens.unwrap_or(0)),
            Self::Usd => format!("${:.2}", b.usd.unwrap_or(0.0)),
        }
    }
}

/// What a budget's window holds now.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Use {
    pub requests: u64,
    pub tokens: u64,
    pub usd: f64,
}

/// A ceiling a call would go past.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spent {
    /// The ceiling, in words (`200 requests`, `50000 tokens`, `$2.00`).
    pub limit: String,
    pub window: String,
    /// Seconds until enough of the window has aged out to let a call through.
    pub reset_in: u64,
}

impl fmt::Display for Spent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} per {} spent; the next call fits in {}", self.limit, self.window, span(self.reset_in))
    }
}

impl Meter {
    /// Let a call through `b` at `now` (unix seconds), or say which ceiling
    /// it would go past. The `Ok` value names the call for [`Meter::settle`].
    pub fn admit(&mut self, b: &Budget, now: u64) -> Result<u64, Spent> {
        let window = b.window_secs();
        self.prune(window, now);
        let calls: Vec<&Call> = self.calls.iter().collect();
        for ceiling in [Ceiling::Requests, Ceiling::Tokens, Ceiling::Usd] {
            if ceiling.reached(b, &calls) {
                // The oldest calls leave first; the call that frees enough
                // room is the first one whose going is enough.
                let k = (1..=calls.len()).find(|&k| !ceiling.reached(b, &calls[k..])).unwrap_or(calls.len());
                let reset_in = calls.get(k.saturating_sub(1)).map_or(window, |c| (c.at + window).saturating_sub(now));
                return Err(Spent { limit: ceiling.limit(b), window: b.window.clone(), reset_in: reset_in.max(1) });
            }
        }
        self.next += 1;
        self.calls.push_back(Call { seq: self.next, at: now, tokens: 0, usd: 0.0 });
        Ok(self.next)
    }

    /// Add what call `seq` used, once it ended. A call already out of the
    /// window no longer counts, so it is not found and nothing is added.
    pub fn settle(&mut self, seq: u64, tokens: u64, usd: Option<f64>) {
        if let Some(c) = self.calls.iter_mut().find(|c| c.seq == seq) {
            c.tokens += tokens;
            c.usd += usd.filter(|u| u.is_finite() && *u > 0.0).unwrap_or(0.0);
        }
    }

    /// What `b`'s window holds at `now`.
    #[must_use]
    pub fn used(&self, b: &Budget, now: u64) -> Use {
        let window = b.window_secs();
        let live = || self.calls.iter().filter(move |c| c.at + window > now);
        Use {
            requests: live().count() as u64,
            tokens: live().map(|c| c.tokens).sum(),
            usd: live().map(|c| c.usd).sum(),
        }
    }

    fn prune(&mut self, window: u64, now: u64) {
        while self.calls.front().is_some_and(|c| c.at + window <= now) {
            self.calls.pop_front();
        }
    }
}

/// A span of seconds, coarsely: `40s`, `3m`, `2h`, `1d`.
fn span(s: u64) -> String {
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s.div_ceil(60)),
        3600..86_400 => format!("{}h", s.div_ceil(3600)),
        _ => format!("{}d", s.div_ceil(86_400)),
    }
}

/// This process's own `[budget]`, and its meter, once set.
static LOCAL: Mutex<Option<(Budget, Meter)>> = Mutex::new(None);

/// Count every model call this process makes against `b` from now on
/// (`construct` sets it once from `[budget]`); an unset `b` counts nothing.
pub fn limit_this_process(b: &Budget) {
    let mut local = LOCAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    *local = (!b.is_unset()).then(|| (b.clone(), Meter::default()));
}

/// A call this process let through its own budget; settle it when it ends.
#[must_use]
pub struct Ticket(Option<u64>);

/// Let one of this process's model calls through its `[budget]`.
pub fn admit_local() -> Result<Ticket, Spent> {
    let mut local = LOCAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    match local.as_mut() {
        Some((b, m)) => m.admit(b, crate::clock::now()).map(|seq| Ticket(Some(seq))),
        None => Ok(Ticket(None)),
    }
}

impl Ticket {
    /// What the call used, once it ended.
    pub fn settle(self, tokens: u64, usd: Option<f64>) {
        let Some(seq) = self.0 else { return };
        if let Some((_, m)) = LOCAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_mut() {
            m.settle(seq, tokens, usd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget(requests: Option<u64>, tokens: Option<u64>, usd: Option<f64>) -> Budget {
        Budget { window: "10m".into(), requests, tokens, usd }
    }

    #[test]
    fn requests_are_counted_when_let_through_and_age_out_of_the_window() {
        let b = budget(Some(2), None, None);
        let mut m = Meter::default();
        assert!(m.admit(&b, 1000).is_ok());
        assert!(m.admit(&b, 1100).is_ok());
        let spent = m.admit(&b, 1200).unwrap_err();
        assert_eq!(spent.limit, "2 requests");
        assert_eq!(spent.reset_in, 400, "the call at 1000 leaves at 1600");
        assert_eq!(spent.to_string(), "2 requests per 10m spent; the next call fits in 7m");
        assert!(m.admit(&b, 1600).is_ok(), "the oldest call has aged out");
        assert_eq!(m.used(&b, 1600).requests, 2);
    }

    #[test]
    fn tokens_and_cost_count_once_a_call_settles() {
        let b = budget(None, Some(1000), Some(0.5));
        let mut m = Meter::default();
        let a = m.admit(&b, 0).unwrap();
        let c = m.admit(&b, 10).unwrap();
        m.settle(a, 600, Some(0.1));
        assert!(m.admit(&b, 20).is_ok(), "600 tokens is under 1000");
        m.settle(c, 500, None);
        let spent = m.admit(&b, 30).unwrap_err();
        assert_eq!((spent.limit.as_str(), spent.reset_in), ("1000 tokens", 570), "the first call frees enough");
        let mut m = Meter::default();
        let a = m.admit(&b, 0).unwrap();
        m.settle(a, 1, Some(0.75));
        assert_eq!(m.admit(&b, 5).unwrap_err().limit, "$0.50");
        assert_eq!(m.used(&b, 5), Use { requests: 1, tokens: 1, usd: 0.75 });
    }

    #[test]
    fn an_unset_budget_lets_everything_through() {
        let mut m = Meter::default();
        for t in 0..1000 {
            assert!(m.admit(&Budget::default(), t).is_ok());
        }
    }
}
