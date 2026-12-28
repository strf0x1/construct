//! Skill outcome and learning-cost reports, derived purely from the project
//! journal, skill `.usage.json` files, and `learn/ledger.jsonl` — no second
//! log file. A verdict only claims what the journal shows.

use crate::event::Event;
use crate::journal::{Entry, Journal};
use crate::skills::{Stack, VIEW_TOOL};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

mod render;
pub use render::{LearnCostReport, StageCost, learn_cost, render_cost_report, render_skills_report};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillVerdict {
    Working,
    FailureRecurring,
    NeverLoaded,
    Unproven,
}

impl SkillVerdict {
    pub fn label(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::FailureRecurring => "failure keeps recurring",
            Self::NeverLoaded => "never loaded",
            Self::Unproven => "unproven",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkillOutcome {
    pub name: String,
    pub scope: String,
    pub created_at: u64,
    pub views: u32,
    pub patches: u32,
    pub pinned: bool,
    pub suggested_sessions: usize,
    pub loaded_sessions: usize,
    pub ignored_sessions: usize,
    pub sessions_before: usize,
    pub sessions_after: usize,
    pub recurrences_before: usize,
    pub recurrences_after: usize,
    pub before_avg_failures: Option<f64>,
    pub after_avg_failures: Option<f64>,
    pub before_avg_steps: Option<f64>,
    pub after_avg_steps: Option<f64>,
    pub before_avg_prompt: Option<f64>,
    pub after_avg_prompt: Option<f64>,
    pub loaded_avg_failures: Option<f64>,
    pub ignored_avg_failures: Option<f64>,
    pub verdict: SkillVerdict,
    pub note: String,
}

#[derive(Default)]
struct Summary {
    started_ms: u64,
    failures: usize,
    steps: u32,
    prompt: u64,
    loaded: HashSet<String>,
    suggested: HashSet<String>,
    failed_tools: Vec<(Option<String>, String)>,
}

fn avg(values: &[f64]) -> Option<f64> {
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
}

fn summaries(journal: Option<&Journal>) -> Vec<Summary> {
    let Some(db) = journal else { return Vec::new() };
    let Ok(sessions) = db.sessions() else { return Vec::new() };
    let mut out = Vec::new();
    for sid in sessions {
        let Ok(entries) = db.since(&sid, 0) else { continue };
        let mut s = Summary::default();
        if let Some(first) = entries.first() {
            s.started_ms = first.at_ms;
        }
        for Entry { event, .. } in &entries {
            match event {
                Event::ToolEnd { ok, output, code, .. } if !*ok => {
                    s.failures += 1;
                    s.failed_tools.push((code.clone(), output.clone()));
                }
                Event::Usage { prompt, .. } => {
                    s.prompt += *prompt;
                }
                Event::TurnEnd { steps, .. } => s.steps += *steps,
                Event::Invoke { skill, .. } => {
                    s.loaded.insert(skill.clone());
                }
                Event::ToolStart { name, args, .. } if name == VIEW_TOOL => {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(args)
                        && let Some(n) = v.get("name").and_then(serde_json::Value::as_str)
                    {
                        s.loaded.insert(n.to_string());
                    }
                }
                Event::Route { skills, .. } => {
                    for e in skills {
                        if let Some(n) = e.split_whitespace().next() {
                            s.suggested.insert(n.to_string());
                        }
                    }
                }
                Event::TurnStart => {}
                _ => {}
            }
        }
        out.push(s);
    }
    out
}

fn linked(obs: &super::Observation, name: &str, description: &str, body: &str) -> bool {
    let skill_text = format!("{name} {description} {body}");
    if super::overlap::overlap(&obs.problem_class, &skill_text) >= 0.3 {
        return true;
    }
    let ev = obs.evidence.trim();
    if ev.len() >= 6 && body.to_lowercase().contains(&ev.to_lowercase()) {
        return true;
    }
    let hay = format!("{} {} {}", obs.problem_class, obs.fix, obs.evidence).to_lowercase();
    [name, description, body]
        .iter()
        .flat_map(|t| {
            t.to_lowercase()
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| w.len() > 3)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .any(|w| hay.contains(&w))
}

fn recurrence_matches(obs: &super::Observation, output: &str) -> bool {
    let ev = obs.evidence.trim();
    (!ev.is_empty() && output.to_lowercase().contains(&ev.to_lowercase()))
        || super::overlap::overlap(ev, output) >= 0.4
        || super::overlap::overlap(&obs.problem_class, output) >= 0.4
}

fn created_ms(db: Option<&Journal>, name: &str, created_at: u64) -> u64 {
    if created_at > 0 {
        return created_at * 1000;
    }
    let Some(db) = db else { return 0 };
    let Ok(rows) = db.learn_usage_rows() else { return 0 };
    // Fallback: earliest LearnUsage row mentioning the skill. at_ms is not
    // stored in this helper's view, so use 0 when created_at is unknown.
    let _ = rows;
    let _ = name;
    0
}

pub fn skill_outcomes(journal: Option<&Journal>, stack: &Stack, ledger: &[super::Observation]) -> Vec<SkillOutcome> {
    let sums = summaries(journal);
    let mut out = Vec::new();
    for skill in stack.library() {
        if skill.name == crate::skills::BUILTIN {
            continue;
        }
        let scope = stack.locate(&skill.name).split(':').next().unwrap_or("global").to_string();
        let mut views = 0;
        let mut patches = 0;
        let mut pinned = false;
        let mut created_at = 0u64;
        for lib in stack.libs() {
            if let Some(u) = lib.usage().get(&skill.name) {
                views = u.views;
                patches = u.patches;
                pinned = u.pinned;
                created_at = u.created_at;
                break;
            }
        }
        let body = std::fs::read_to_string(skill.dir.join("SKILL.md")).unwrap_or_default();
        let linked_obs: Vec<&super::Observation> =
            ledger.iter().filter(|o| linked(o, &skill.name, &skill.description, &body)).collect();
        let created = created_ms(journal, &skill.name, created_at);
        let mut before = Vec::new();
        let mut after = Vec::new();
        for s in &sums {
            let rec = linked_obs.iter().any(|o| s.failed_tools.iter().any(|(_, out)| recurrence_matches(o, out)));
            if s.started_ms < created {
                before.push((s, rec));
            } else {
                after.push((s, rec));
            }
        }
        let rec_before = before.iter().filter(|(_, r)| *r).count();
        let rec_after = after.iter().filter(|(_, r)| *r).count();
        let suggested = after.iter().filter(|(s, _)| s.suggested.contains(&skill.name)).count();
        let loaded = after.iter().filter(|(s, _)| s.loaded.contains(&skill.name)).count();
        let ignored =
            after.iter().filter(|(s, _)| s.suggested.contains(&skill.name) && !s.loaded.contains(&skill.name)).count();
        let loaded_avg = avg(&after
            .iter()
            .filter(|(s, _)| s.loaded.contains(&skill.name))
            .map(|(s, _)| s.failures as f64)
            .collect::<Vec<_>>());
        let ignored_avg = avg(&after
            .iter()
            .filter(|(s, _)| s.suggested.contains(&skill.name) && !s.loaded.contains(&skill.name))
            .map(|(s, _)| s.failures as f64)
            .collect::<Vec<_>>());
        let verdict = if rec_after > 0 {
            SkillVerdict::FailureRecurring
        } else if after.len() >= 3 && loaded == 0 && views == 0 {
            SkillVerdict::NeverLoaded
        } else if loaded >= 2 && (rec_before > 0 || before_avg(&before).zip(loaded_avg).is_some_and(|(b, l)| l <= b)) {
            SkillVerdict::Working
        } else {
            SkillVerdict::Unproven
        };
        let note = match verdict {
            SkillVerdict::Unproven => {
                format!("sample too small (loaded in {loaded} session(s), {} after creation)", after.len())
            }
            SkillVerdict::FailureRecurring => format!("failure recurs in {rec_after} post-creation session(s)"),
            SkillVerdict::NeverLoaded => "not loaded in any post-creation session".to_string(),
            SkillVerdict::Working => "loaded and failures did not increase".to_string(),
        };
        out.push(SkillOutcome {
            name: skill.name,
            scope,
            created_at,
            views,
            patches,
            pinned,
            suggested_sessions: suggested,
            loaded_sessions: loaded,
            ignored_sessions: ignored,
            sessions_before: before.len(),
            sessions_after: after.len(),
            recurrences_before: rec_before,
            recurrences_after: rec_after,
            before_avg_failures: before_avg(&before),
            after_avg_failures: avg(&after.iter().map(|(s, _)| s.failures as f64).collect::<Vec<_>>()),
            before_avg_steps: avg(&before.iter().map(|(s, _)| s.steps as f64).collect::<Vec<_>>()),
            after_avg_steps: avg(&after.iter().map(|(s, _)| s.steps as f64).collect::<Vec<_>>()),
            before_avg_prompt: avg(&before.iter().map(|(s, _)| s.prompt as f64).collect::<Vec<_>>()),
            after_avg_prompt: avg(&after.iter().map(|(s, _)| s.prompt as f64).collect::<Vec<_>>()),
            loaded_avg_failures: loaded_avg,
            ignored_avg_failures: ignored_avg,
            verdict,
            note,
        });
    }
    out
}

fn before_avg(v: &[(&Summary, bool)]) -> Option<f64> {
    avg(&v.iter().map(|(s, _)| s.failures as f64).collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{Event, payload::LearnUsage};
    use crate::journal::Journal;

    fn seed(dir: &std::path::Path, rows: Vec<(&str, i64, Event)>) {
        let file = dir.join("journal.sqlite");
        let db = Journal::open(&file).unwrap();
        drop(db);
        let conn = rusqlite::Connection::open(&file).unwrap();
        for (sid, at, ev) in rows {
            let v = serde_json::to_value(ev).unwrap();
            conn.execute(
                "INSERT INTO events (session_id, type, v, at_ms, payload) VALUES (?1, ?2, 1, ?3, ?4)",
                rusqlite::params![sid, v["event"].as_str().unwrap(), at, v.to_string()],
            )
            .unwrap();
        }
    }

    fn head(id: &str) -> Event {
        Event::Head {
            id: id.into(),
            harness: "construct".into(),
            version: "test".into(),
            cwd: "/tmp".into(),
            model: "m".into(),
            manifest: crate::manifest::Manifest::new(&crate::config::Config::default(), vec![]),
            parent_session: None,
            parent_call_id: None,
            origin: None,
            fork_of: None,
            fork_seq: None,
        }
    }

    fn fail(id: &str, output: &str) -> Event {
        Event::ToolEnd {
            id: id.into(),
            name: "shell".into(),
            ok: false,
            output: output.into(),
            ms: 1,
            kind: crate::event::OutputKind::Plain,
            data: None,
            code: Some("x".into()),
            images: vec![],
        }
    }

    fn write_skill(paths: &crate::config::Paths, name: &str, desc: &str, body: &str, created: u64) {
        let dir = paths.skills_dir().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), format!("---\nname: {name}\ndescription: {desc}\n---\n\n{body}\n"))
            .unwrap();
        let mut map: std::collections::BTreeMap<String, crate::skills::Usage> =
            std::fs::read_to_string(paths.skills_dir().join(".usage.json"))
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or_default();
        map.insert(name.to_string(), crate::skills::Usage { created_at: created, ..Default::default() });
        std::fs::write(paths.skills_dir().join(".usage.json"), serde_json::to_string(&map).unwrap()).unwrap();
    }

    #[test]
    fn verdicts_from_journal() {
        let dir = std::env::temp_dir().join(format!("construct-report-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = crate::config::Paths { home: dir.clone() };
        write_skill(&paths, "bad-fix", "Fix checksum errors", "Run checksum fix.", 2);
        // bad-fix created at 2000ms; session s1 at 1000 fails, s2 at 3000 fails again
        seed(
            &dir,
            vec![
                ("s1", 1_000, head("s1")),
                ("s1", 1_001, fail("c1", "ERR_CHECKSUM_MISMATCH")),
                ("s2", 3_000, head("s2")),
                ("s2", 3_001, fail("c2", "ERR_CHECKSUM_MISMATCH")),
            ],
        );
        let db = Journal::read_only(&dir.join("journal.sqlite")).unwrap();
        let stack = Stack::new(&paths, None);
        let ledger = vec![super::super::Observation {
            problem_class: "checksum mismatch".into(),
            evidence: "ERR_CHECKSUM_MISMATCH".into(),
            ..Default::default()
        }];
        let out = skill_outcomes(Some(&db), &stack, &ledger);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].verdict, SkillVerdict::FailureRecurring, "{out:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cost_aggregates_stages() {
        let dir = std::env::temp_dir().join(format!("construct-report-cost-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        seed(
            &dir,
            vec![
                (
                    "s1",
                    1_000,
                    Event::LearnUsage(LearnUsage {
                        stage: "hybrid".into(),
                        calls: 2,
                        prompt: 100,
                        completion: 10,
                        cost: Some(0.01),
                        skills_written: vec!["x".into()],
                        ..Default::default()
                    }),
                ),
                (
                    "curator",
                    2_000,
                    Event::LearnUsage(LearnUsage {
                        stage: "curator".into(),
                        calls: 1,
                        prompt: 5,
                        ..Default::default()
                    }),
                ),
            ],
        );
        let db = Journal::read_only(&dir.join("journal.sqlite")).unwrap();
        let r = learn_cost(Some(&db), &[]);
        assert_eq!((r.passes, r.sessions_reviewed, r.calls), (2, 1, 3));
        assert_eq!(r.prompt_tokens, 105);
        assert_eq!(r.cost_usd, Some(0.01));
        assert_eq!(r.skills_written, 1);
        assert_eq!(r.by_stage.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
