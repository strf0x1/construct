//! What the JS scripts run under (`[script]`, #436): the ceilings the
//! script roles had as constants until now (#417) — heap memory, a
//! wall-clock timeout, the output a call may hand back, and the caps on
//! the calls the roles that call tools may make.
//!
//! The design choice: one table per role, because a wake filter runs per
//! event between the bus's firings and a code mode program runs inside a
//! turn; what one may spend is not the other's budget. The defaults are
//! those constants, so an unset `[script]` changes nothing.

use serde::{Deserialize, Serialize};

use super::parse_duration;
use std::time::Duration;

/// The wake filters (`$CONSTRUCT_HOME/scripts/wakes/` and a project's
/// approved ones), per event: a glance, not a job.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ScriptWakesConfig {
    /// The heap ceiling for one script's runtime, in megabytes.
    pub memory_mb: usize,
    /// The wall clock for loading a script and running `onEvent`, a
    /// duration like `"500ms"`.
    pub timeout: String,
    /// The most bytes a script may hand back — a wake's summary and data.
    pub output_kb: usize,
    /// The most read-only tool calls one script may make on one event (#435).
    pub calls: usize,
    /// The most tool time one script may spend on one event, held off its
    /// own clock, a duration like `"5s"`.
    pub tool_time: String,
}

impl Default for ScriptWakesConfig {
    fn default() -> Self {
        Self { memory_mb: 16, timeout: "500ms".into(), output_kb: 16, calls: 4, tool_time: "5s".into() }
    }
}

impl ScriptWakesConfig {
    fn validate(&self) -> Result<(), String> {
        ceilings(self.memory_mb, &self.timeout, self.output_kb, "script.wakes")?;
        if self.calls == 0 {
            return Err("script.wakes.calls must be at least 1".into());
        }
        duration(&self.tool_time, "script.wakes.tool_time")?;
        Ok(())
    }
}

/// Tool scripts (the operator's and a project's approved ones), per run:
/// more time and output than a wake filter, since a tool's answer goes to
/// the model.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ScriptToolsConfig {
    /// The heap ceiling for one script's runtime, in megabytes.
    pub memory_mb: usize,
    /// The wall clock for loading a script and running one tool, a
    /// duration like `"5s"`.
    pub timeout: String,
    /// The most bytes a tool may hand back to the model.
    pub output_kb: usize,
    /// The most tool calls one script may make on one run.
    pub calls: usize,
}

impl Default for ScriptToolsConfig {
    fn default() -> Self {
        Self { memory_mb: 32, timeout: "5s".into(), output_kb: 64, calls: 32 }
    }
}

impl ScriptToolsConfig {
    fn validate(&self) -> Result<(), String> {
        ceilings(self.memory_mb, &self.timeout, self.output_kb, "script.tools")?;
        if self.calls == 0 {
            return Err("script.tools.calls must be at least 1".into());
        }
        Ok(())
    }
}

/// A code mode program, per call: the most room, since a program stands in
/// for several tool rounds.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ScriptCodeConfig {
    /// The heap ceiling for one program's runtime, in megabytes.
    pub memory_mb: usize,
    /// The wall clock for one program, a duration like `"10s"`.
    pub timeout: String,
    /// The most bytes a program may hand back to the model.
    pub output_kb: usize,
    /// The most tool calls one program may make.
    pub calls: usize,
    /// The most tool calls one program may run at the same time.
    pub parallel: usize,
}

impl Default for ScriptCodeConfig {
    fn default() -> Self {
        Self { memory_mb: 64, timeout: "10s".into(), output_kb: 256, calls: 64, parallel: 8 }
    }
}

impl ScriptCodeConfig {
    fn validate(&self) -> Result<(), String> {
        ceilings(self.memory_mb, &self.timeout, self.output_kb, "script.codemode")?;
        if self.calls == 0 {
            return Err("script.codemode.calls must be at least 1".into());
        }
        if self.parallel == 0 {
            return Err("script.codemode.parallel must be at least 1".into());
        }
        Ok(())
    }
}

/// The `[script]` table: the ceilings each script role runs under (#436).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
#[derive(Default)]
pub struct ScriptConfig {
    /// Wake-filter scripts (`$CONSTRUCT_HOME/scripts/wakes/`), per event.
    pub wakes: ScriptWakesConfig,
    /// Tool scripts, per run.
    pub tools: ScriptToolsConfig,
    /// Code-mode programs, per call.
    pub codemode: ScriptCodeConfig,
}

impl ScriptConfig {
    /// Whether an ordinary config can skip serializing it.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Every ceiling is positive and every duration parses. A zero heap or
    /// timeout would stop every script of its role, so it is a config
    /// error, caught at load, not something to fall back from at run time.
    pub fn validate(&self) -> Result<(), String> {
        self.wakes.validate()?;
        self.tools.validate()?;
        self.codemode.validate()?;
        Ok(())
    }
}

/// One role's memory and output ceilings: at least 1 of each, and a
/// timeout that parses and is positive.
fn ceilings(memory_mb: usize, timeout: &str, output_kb: usize, field: &str) -> Result<(), String> {
    if memory_mb == 0 {
        return Err(format!("{field}.memory_mb must be at least 1"));
    }
    if memory_mb.checked_mul(1 << 20).is_none() {
        return Err(format!("{field}.memory_mb is too large"));
    }
    if output_kb == 0 {
        return Err(format!("{field}.output_kb must be at least 1"));
    }
    if output_kb.checked_mul(1 << 10).is_none() {
        return Err(format!("{field}.output_kb is too large"));
    }
    duration(timeout, &format!("{field}.timeout")).map(|_| ())
}

fn duration(value: &str, field: &str) -> Result<Duration, String> {
    parse_duration(value).map_err(|e| format!("{field}: {e}")).and_then(|d| {
        (d > Duration::ZERO).then_some(d).ok_or_else(|| format!("{field}: must be positive, got {value:?}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_old_constants_and_validate() {
        let d = ScriptConfig::default();
        assert!(d.is_default() && d.validate().is_ok());
        // The ceilings each role ran under before `[script]` existed, so an
        // unset table changes nothing.
        assert_eq!(
            (d.wakes.memory_mb, d.wakes.timeout.as_str(), d.wakes.output_kb, d.wakes.calls, d.wakes.tool_time.as_str()),
            (16, "500ms", 16, 4, "5s")
        );
        assert_eq!((d.tools.memory_mb, d.tools.timeout.as_str(), d.tools.output_kb, d.tools.calls), (32, "5s", 64, 32));
        assert_eq!(
            (
                d.codemode.memory_mb,
                d.codemode.timeout.as_str(),
                d.codemode.output_kb,
                d.codemode.calls,
                d.codemode.parallel
            ),
            (64, "10s", 256, 64, 8)
        );
    }

    #[test]
    fn a_zero_ceiling_or_a_bad_duration_is_a_config_error() {
        let zero =
            ScriptConfig { tools: ScriptToolsConfig { memory_mb: 0, ..Default::default() }, ..Default::default() };
        assert!(zero.validate().is_err());
        let zero_out =
            ScriptConfig { wakes: ScriptWakesConfig { output_kb: 0, ..Default::default() }, ..Default::default() };
        assert!(zero_out.validate().is_err());
        let zero_calls =
            ScriptConfig { codemode: ScriptCodeConfig { parallel: 0, ..Default::default() }, ..Default::default() };
        assert!(zero_calls.validate().is_err());
        let bad = ScriptConfig {
            tools: ScriptToolsConfig { timeout: "soon".into(), ..Default::default() },
            ..Default::default()
        };
        assert!(bad.validate().is_err());
        let zero_time = ScriptConfig {
            wakes: ScriptWakesConfig { tool_time: "0s".into(), ..Default::default() },
            ..Default::default()
        };
        assert!(zero_time.validate().is_err());
        let huge_mem = ScriptConfig {
            tools: ScriptToolsConfig { memory_mb: usize::MAX, ..Default::default() },
            ..Default::default()
        };
        assert!(huge_mem.validate().is_err());
        let huge_out = ScriptConfig {
            wakes: ScriptWakesConfig { output_kb: usize::MAX, ..Default::default() },
            ..Default::default()
        };
        assert!(huge_out.validate().is_err());
    }
}
