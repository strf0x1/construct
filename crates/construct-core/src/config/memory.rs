//! The `[memory]` table: prompt budgets for durable memory.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryConfig {
    /// Characters of machine memory kept in the prompt.
    pub memory_chars: usize,
    /// Characters of user memory kept in the prompt.
    pub user_chars: usize,
    /// Cap on the current repo's notes (`$CONSTRUCT_HOME/projects/<id>/NOTES.md`).
    pub project_chars: usize,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        // Hermes's defaults: small enough to stay in every prompt.
        Self { memory_chars: 2200, user_chars: 1375, project_chars: 1500 }
    }
}
