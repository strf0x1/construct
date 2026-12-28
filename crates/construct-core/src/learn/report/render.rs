//! Cost aggregation and plain-text rendering for the learning report.

use super::{SkillOutcome, SkillVerdict};
use crate::event::payload::LearnUsage;
use crate::journal::Journal;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StageCost {
    pub stage: String,
    pub passes: usize,
    pub calls: u32,
    pub prompt: u64,
    pub completion: u64,
    pub cached: u64,
    pub cost: Option<f64>,
    pub jev_calls: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LearnCostReport {
    pub passes: usize,
    pub sessions_reviewed: usize,
    pub calls: u32,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cached_tokens: u64,
    pub cost_usd: Option<f64>,
    pub ms: u64,
    pub jev_calls: u32,
    pub skills_written: usize,
    pub skills_working: usize,
    pub skills_recurring: usize,
    pub skills_never_loaded: usize,
    pub skills_unproven: usize,
    pub by_stage: Vec<StageCost>,
}

pub fn learn_cost(journal: Option<&Journal>, outcomes: &[SkillOutcome]) -> LearnCostReport {
    let rows: Vec<(String, LearnUsage)> = journal.and_then(|db| db.learn_usage_rows().ok()).unwrap_or_default();
    let mut by: BTreeMap<String, StageCost> = BTreeMap::new();
    let mut sessions: HashSet<String> = HashSet::new();
    let mut totals = LearnCostReport {
        passes: rows.len(),
        sessions_reviewed: 0,
        calls: 0,
        prompt_tokens: 0,
        completion_tokens: 0,
        cached_tokens: 0,
        cost_usd: None,
        ms: 0,
        jev_calls: 0,
        skills_written: 0,
        skills_working: 0,
        skills_recurring: 0,
        skills_never_loaded: 0,
        skills_unproven: 0,
        by_stage: Vec::new(),
    };
    for (sid, u) in &rows {
        if sid != "curator" {
            sessions.insert(sid.clone());
        }
        totals.calls += u.calls;
        totals.prompt_tokens += u.prompt;
        totals.completion_tokens += u.completion;
        totals.cached_tokens += u.cached;
        totals.ms += u.ms;
        totals.jev_calls += u.jev_calls;
        totals.skills_written += u.skills_written.len();
        if let Some(c) = u.cost {
            totals.cost_usd = Some(totals.cost_usd.unwrap_or(0.0) + c);
        }
        let e = by.entry(u.stage.clone()).or_insert(StageCost {
            stage: u.stage.clone(),
            passes: 0,
            calls: 0,
            prompt: 0,
            completion: 0,
            cached: 0,
            cost: None,
            jev_calls: 0,
        });
        e.passes += 1;
        e.calls += u.calls;
        e.prompt += u.prompt;
        e.completion += u.completion;
        e.cached += u.cached;
        e.jev_calls += u.jev_calls;
        if let Some(c) = u.cost {
            e.cost = Some(e.cost.unwrap_or(0.0) + c);
        }
    }
    totals.sessions_reviewed = sessions.len();
    totals.by_stage = by.into_values().collect();
    for o in outcomes {
        match o.verdict {
            SkillVerdict::Working => totals.skills_working += 1,
            SkillVerdict::FailureRecurring => totals.skills_recurring += 1,
            SkillVerdict::NeverLoaded => totals.skills_never_loaded += 1,
            SkillVerdict::Unproven => totals.skills_unproven += 1,
        }
    }
    totals
}

pub fn render_skills_report(outcomes: &[SkillOutcome]) -> String {
    if outcomes.is_empty() {
        return "No skills in the library.\n".to_string();
    }
    let mut s = String::from("Skill outcomes (from journal)\n");
    for o in outcomes {
        s.push_str(&format!(
            "{name} [{scope}] {verdict}: loaded {loaded}/{after} after creation, recurrences {rb}->{ra}, views {views}, patches {patches}{pin}\n  {note}\n",
            name = o.name,
            scope = o.scope,
            verdict = o.verdict.label(),
            loaded = o.loaded_sessions,
            after = o.sessions_after,
            rb = o.recurrences_before,
            ra = o.recurrences_after,
            views = o.views,
            patches = o.patches,
            pin = if o.pinned { ", pinned" } else { "" },
            note = o.note
        ));
    }
    s
}

pub fn render_cost_report(r: &LearnCostReport) -> String {
    let cost = r.cost_usd.map_or("n/a".to_string(), |c| format!("${c:.4}"));
    let mut s = format!(
        "Learning cost: {} passes, {} sessions reviewed, {} calls, {} prompt / {} completion tokens ({} cached), {cost}, {}ms, {} jev calls, {} skills written\n",
        r.passes,
        r.sessions_reviewed,
        r.calls,
        r.prompt_tokens,
        r.completion_tokens,
        r.cached_tokens,
        r.ms,
        r.jev_calls,
        r.skills_written
    );
    for st in &r.by_stage {
        let c = st.cost.map_or("n/a".to_string(), |c| format!("${c:.4}"));
        s.push_str(&format!(
            "  {}: {} passes, {} calls, {} prompt / {} completion tokens, {c}, {} jev calls\n",
            st.stage, st.passes, st.calls, st.prompt, st.completion, st.jev_calls
        ));
    }
    s.push_str(&format!(
        "Skills: {} working, {} recurring, {} never loaded, {} unproven\n",
        r.skills_working, r.skills_recurring, r.skills_never_loaded, r.skills_unproven
    ));
    s
}
