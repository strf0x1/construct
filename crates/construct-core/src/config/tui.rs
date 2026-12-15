//! The `[tui]` section (#522): how the full-screen interface presents the
//! model's thinking. One enum, four modes; the TUI reads it at startup and
//! `/thinking` (or alt-t) overrides it for the session.

use serde::{Deserialize, Serialize};

/// How reasoning (`<think>` text, `reasoning_content`, OpenRouter's
/// `reasoning_details`) appears in the transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningMode {
    /// No reasoning in the transcript at all, streaming or settled. The
    /// journal and the ctrl+o inspector still carry it.
    Hidden,
    /// The default: while streaming, the `✻ thinking` indicator alone;
    /// settled, one faint `✻ thought for X.Xs` line.
    #[default]
    Summary,
    /// What construct shipped before this section existed: a 3-line rolling
    /// tail while streaming, one line settled.
    Preview,
    /// The full reasoning inline, settled or not.
    Expanded,
}

impl ReasoningMode {
    /// Every mode, in the order `/thinking` lists them.
    pub const ALL: [ReasoningMode; 4] =
        [ReasoningMode::Hidden, ReasoningMode::Summary, ReasoningMode::Preview, ReasoningMode::Expanded];

    /// The lowercase name a config file writes and notices print.
    pub fn name(self) -> &'static str {
        match self {
            ReasoningMode::Hidden => "hidden",
            ReasoningMode::Summary => "summary",
            ReasoningMode::Preview => "preview",
            ReasoningMode::Expanded => "expanded",
        }
    }

    /// The name as a mode, or `None` for anything else.
    pub fn parse(name: &str) -> Option<ReasoningMode> {
        ReasoningMode::ALL.into_iter().find(|m| m.name() == name)
    }
}

/// `[tui]` (#522). Skipped from the config hash when default, like the other
/// sections that only matter when changed.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TuiConfig {
    /// How reasoning appears in the transcript (#522).
    pub reasoning: ReasoningMode,
}

impl TuiConfig {
    pub fn is_default(&self) -> bool {
        self.reasoning == ReasoningMode::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_is_summary() {
        assert_eq!(TuiConfig::default().reasoning, ReasoningMode::Summary);
        assert!(TuiConfig::default().is_default());
        let v = toml::to_string(&TuiConfig::default()).unwrap();
        assert!(v.contains("summary"), "{v}");
    }

    #[test]
    fn every_mode_round_trips_through_its_name() {
        for m in ReasoningMode::ALL {
            assert_eq!(ReasoningMode::parse(m.name()), Some(m));
            let cfg: TuiConfig = toml::from_str(&format!("reasoning = \"{}\"", m.name())).unwrap();
            assert_eq!(cfg.reasoning, m);
            assert!(!cfg.is_default() || m == ReasoningMode::Summary);
        }
    }

    #[test]
    fn an_unknown_mode_is_not_a_mode() {
        assert_eq!(ReasoningMode::parse("verbose"), None);
        assert_eq!(ReasoningMode::parse("Summary"), None);
        assert!(toml::from_str::<TuiConfig>("reasoning = \"verbose\"").is_err());
    }
}
