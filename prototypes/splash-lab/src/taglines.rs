//! Candidate lines for under the wordmark, grouped by what picks them. The lab
//! cycles through all of them; `roll` shows how a weighted random pick at
//! startup would feel. A real pick would be seeded by the session id, so a
//! resize or redraw never changes the line under you.

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// Who construct is. The bulk of the pool.
    Craft,
    /// Knows what time it is where you are.
    Clock,
    /// Real numbers from this home: what it has learned so far.
    Learned,
    /// About one launch in fifty.
    Rare,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Craft => "craft",
            Kind::Clock => "clock",
            Kind::Learned => "learned",
            Kind::Rare => "rare",
        }
    }
}

pub const LINES: &[(Kind, &str)] = &[
    (Kind::Craft, "lean · fast · learns as it goes"),
    (Kind::Craft, "small binary, long memory"),
    (Kind::Craft, "fast to start, slow to forget"),
    (Kind::Craft, "sharper every session"),
    (Kind::Craft, "it remembers what worked"),
    (Kind::Craft, "writes its own playbook as it goes"),
    (Kind::Craft, "one binary. no ceremony."),
    (Kind::Craft, "built from small, honest parts"),
    (Kind::Craft, "sandboxed hands, open mind"),
    (Kind::Craft, "measure twice, cut once"),
    (Kind::Craft, "everything it needs, nothing it doesn't"),
    (Kind::Craft, "it took notes last time"),
    (Kind::Craft, "what are we building?"),
    (Kind::Clock, "good morning. what are we building?"),
    (Kind::Clock, "afternoon. let's make something."),
    (Kind::Clock, "evening. one more thing?"),
    (Kind::Clock, "up late? let's make it count."),
    (Kind::Clock, "it's friday. ship something small."),
    (Kind::Clock, "a weekend project. the best kind."),
    (Kind::Learned, "7 skills learned · 23 things remembered"),
    (Kind::Learned, "41 sessions in, still taking notes"),
    (Kind::Learned, "learned something new last time: rust-release"),
    (Kind::Rare, "hand-assembled, one cell at a time"),
    (Kind::Rare, "you found a rare one. that's the whole prize."),
    (Kind::Rare, "no yaks were shaved in the making of this session"),
];

/// A weighted pick: mostly craft, sometimes the clock or what it has
/// learned, rarely a rare one. `r` is uniform in 0..1.
pub fn roll(r: f32, r2: f32) -> usize {
    let kind = match r {
        x if x < 0.02 => Kind::Rare,
        x if x < 0.17 => Kind::Learned,
        x if x < 0.45 => Kind::Clock,
        _ => Kind::Craft,
    };
    let pool: Vec<usize> = (0..LINES.len()).filter(|&i| LINES[i].0 == kind).collect();
    pool[((r2 * pool.len() as f32) as usize).min(pool.len() - 1)]
}
