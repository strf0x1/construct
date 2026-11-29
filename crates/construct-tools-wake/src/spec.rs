//! What the model asks for, as a `[[wakes]]` trigger: the one place the
//! tool's arguments become a `WakeTriggerConfig` and are held to its limits.
//!
//! The design choice: a wake the agent sets is the same trigger an operator
//! writes, run by the same sources, so `config::validate_wakes` judges both.
//! What the agent may not choose is fixed here: trust follows the kind's
//! default (a command, file or log is always untrusted data), and only the
//! kinds that watch something local are on offer (`cli` and `webhook` are an
//! operator's).

use construct_core::config::{WakeRuntimeConfig, WakeTriggerConfig, parse_duration, validate_wakes};
use construct_core::tools::arg;
use serde_json::Value;
use std::time::Duration;

/// The kinds the agent may set.
pub const KINDS: [&str; 4] = ["timer", "command", "file", "log"];
/// Wakes one session may have set at once, paused ones included.
pub const MAX_WAKES: usize = 8;
/// How often a wake fires before it is gone, unless `fires` says otherwise.
pub const FIRES_DEFAULT: u32 = 5;
pub const FIRES_MAX: u32 = 50;
/// How long a wake lasts, unless `for` says otherwise.
pub const LASTS_DEFAULT: Duration = Duration::from_secs(30 * 60);
pub const LASTS_MAX: Duration = Duration::from_secs(24 * 60 * 60);
/// The shortest `every` a timer or command may have: each fire is a turn.
pub const EVERY_MIN: Duration = Duration::from_secs(5);
/// A persistent wake's name becomes a file name (a log's cursor) and a lane.
const NAME_MAX: usize = 64;

/// One wake the model asked for.
#[derive(Debug, Clone)]
pub struct Plan {
    pub trigger: WakeTriggerConfig,
    pub fires: u32,
    pub lasts: Duration,
}

/// `create`'s arguments as a trigger named `name`, checked as config is.
pub fn parse(args: &Value, name: &str) -> Result<Plan, String> {
    let kind = arg(args, "kind").ok_or("create needs kind: one of timer, command, file, log")?;
    if !KINDS.contains(&kind) {
        return Err(format!("kind must be one of {}, not {kind:?}", KINDS.join(", ")));
    }
    let text = |k: &str| arg(args, k).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let trigger = WakeTriggerConfig {
        name: name.to_string(),
        kind: kind.to_string(),
        every: text("every"),
        command: text("command"),
        path: text("path"),
        pattern: text("match"),
        debounce: text("debounce"),
        prompt: text("note"),
        ..Default::default()
    };
    if kind == "command" && trigger.command.is_none() {
        return Err("a command wake needs command: the shell command to run each time".into());
    }
    if matches!(kind, "timer" | "command") {
        let every = trigger.every.as_deref().ok_or(format!("a {kind} wake needs every, like \"5m\""))?;
        let every = parse_duration(every).map_err(|e| format!("every: {e}"))?;
        if every < EVERY_MIN {
            return Err(format!("every must be at least {}s: each fire starts a turn", EVERY_MIN.as_secs()));
        }
    }
    validate_wakes(&WakeRuntimeConfig::default(), std::slice::from_ref(&trigger))?;
    let fires = match args.get("fires") {
        None | Some(Value::Null) => FIRES_DEFAULT,
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=u64::from(FIRES_MAX)).contains(n))
            .map(|n| n as u32)
            .ok_or(format!("fires must be a whole number from 1 to {FIRES_MAX}"))?,
    };
    let lasts = match text("for") {
        None => LASTS_DEFAULT,
        Some(s) => parse_duration(&s).map_err(|e| format!("for: {e}"))?,
    };
    if lasts.is_zero() || lasts > LASTS_MAX {
        return Err(format!("for must be more than zero and at most {}h", LASTS_MAX.as_secs() / 3600));
    }
    Ok(Plan { trigger, fires, lasts })
}

/// A persistent wake's name: what an operator would type in `[[wakes]]`.
pub fn name(raw: Option<&str>) -> Result<String, String> {
    let n = raw.map(str::trim).unwrap_or_default();
    let ok =
        !n.is_empty() && n.len() <= NAME_MAX && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok {
        Ok(n.to_string())
    } else {
        Err(format!("a persistent wake needs name: letters, digits, - or _, at most {NAME_MAX}"))
    }
}

/// The entry a persistent wake adds to `config.toml`, as the user is shown it.
pub fn entry(trigger: &WakeTriggerConfig) -> String {
    let body = toml::to_string(trigger).unwrap_or_else(|e| format!("# could not render: {e}\n"));
    format!("[[wakes]]\n{body}")
}

/// One line for a trigger: its kind and what it watches.
pub fn describe(t: &WakeTriggerConfig) -> String {
    let what = match t.kind.as_str() {
        "timer" => format!("every {}", t.every.as_deref().unwrap_or("?")),
        "command" => format!("every {}: {}", t.every.as_deref().unwrap_or("?"), t.command.as_deref().unwrap_or("")),
        "log" => format!("{} /{}/", t.watched().join(" "), t.pattern.as_deref().unwrap_or("")),
        _ => t.watched().join(" "),
    };
    format!("{} {}", t.kind, construct_core::text::truncate(&what, 100))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_timer_takes_defaults_and_stays_trusted() {
        let p = parse(&json!({"kind": "timer", "every": "1m"}), "t").unwrap();
        assert_eq!((p.fires, p.lasts), (FIRES_DEFAULT, LASTS_DEFAULT));
        assert!(!p.trigger.is_untrusted());
        let p = parse(&json!({"kind": "log", "path": "a.log", "match": "ERR"}), "l").unwrap();
        assert!(p.trigger.is_untrusted(), "a log line is data, whatever the model says");
    }

    #[test]
    fn limits_and_operator_kinds_are_refused() {
        let e = |a: Value| parse(&a, "x").unwrap_err();
        assert!(e(json!({"kind": "webhook"})).contains("kind must be"));
        assert!(e(json!({"kind": "cli"})).contains("kind must be"));
        assert!(e(json!({"kind": "timer", "every": "1s"})).contains("at least 5s"));
        assert!(e(json!({"kind": "timer"})).contains("needs every"));
        assert!(e(json!({"kind": "command", "every": "1m"})).contains("needs command"));
        assert!(e(json!({"kind": "log", "path": "a.log"})).contains("match"));
        assert!(e(json!({"kind": "timer", "every": "1m", "fires": 0})).contains("fires"));
        assert!(e(json!({"kind": "timer", "every": "1m", "fires": 51})).contains("fires"));
        assert!(e(json!({"kind": "timer", "every": "1m", "for": "25h"})).contains("at most 24h"));
    }

    #[test]
    fn a_persistent_name_is_a_safe_basename() {
        assert_eq!(name(Some(" nightly-ci ")).unwrap(), "nightly-ci");
        for bad in [None, Some(""), Some("../x"), Some("a b"), Some(&*"x".repeat(65))] {
            assert!(name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_entry_shown_is_the_entry_written() {
        let p = parse(&json!({"kind": "timer", "every": "1h", "note": "check CI"}), "ci").unwrap();
        let shown = entry(&p.trigger);
        assert!(shown.starts_with("[[wakes]]\nname = \"ci\"\nkind = \"timer\"\nevery = \"1h\""), "{shown}");
        assert!(shown.contains("prompt = \"check CI\""), "{shown}");
    }
}
