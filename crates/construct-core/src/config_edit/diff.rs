//! The settings an edit changes, one per unit `config::class` names: a
//! leaf, a list, or a user-named entry such as `[mcp.<name>]`, each with
//! its class by direction.
//!
//! The design choice: a list's class comes from what was added and what was
//! removed, not from the key alone, so dropping an allow entry is inert while
//! dropping a deny entry is locked; any key the table doesn't reach is
//! compared whole as a grant.

use crate::config::class::{Class, KeyClass, Place, UNKNOWN, place};
use toml::Value;

/// One changed unit.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub path: Vec<String>,
    pub old: Option<Value>,
    pub new: Option<Value>,
    class: KeyClass,
}

impl Change {
    pub fn key(&self) -> String {
        self.path.iter().map(|k| super::view::key_repr(k)).collect::<Vec<_>>().join(".")
    }

    /// Items in the new list and not the old one (a list unit's growth).
    pub fn added(&self) -> Vec<&Value> {
        let old = items(self.old.as_ref());
        items(self.new.as_ref()).into_iter().filter(|v| !old.contains(v)).collect()
    }

    fn removed(&self) -> Vec<&Value> {
        let new = items(self.new.as_ref());
        items(self.old.as_ref()).into_iter().filter(|v| !new.contains(v)).collect()
    }

    fn is_list(&self) -> bool {
        [&self.old, &self.new].iter().all(|v| v.as_ref().is_none_or(Value::is_array))
    }

    /// What this change is: a list by what it adds and removes, anything
    /// else by whether it is set or removed.
    pub fn class(&self) -> Class {
        if self.is_list() {
            let add = (!self.added().is_empty()).then_some(self.class.add);
            let remove = (!self.removed().is_empty()).then_some(self.class.remove);
            return add.into_iter().chain(remove).max().unwrap_or(Class::Inert);
        }
        if self.new.is_none() { self.class.remove } else { self.class.add }
    }

    /// Whether removing (rather than adding or changing) decided the class.
    pub fn narrows_by_removal(&self) -> bool {
        if self.is_list() { !self.removed().is_empty() && self.added().is_empty() } else { self.new.is_none() }
    }
}

fn items(v: Option<&Value>) -> Vec<&Value> {
    v.and_then(Value::as_array).map(|a| a.iter().collect()).unwrap_or_default()
}

/// Every unit that differs between `old` and `new`, in key order.
pub fn changes(old: &toml::Table, new: &toml::Table) -> Vec<Change> {
    let mut out = vec![];
    tables(&mut vec![], Some(old), Some(new), &mut out);
    out
}

fn tables(path: &mut Vec<String>, old: Option<&toml::Table>, new: Option<&toml::Table>, out: &mut Vec<Change>) {
    let keys: std::collections::BTreeSet<&String> = old.into_iter().chain(new).flat_map(|t| t.keys()).collect();
    for key in keys {
        path.push(key.clone());
        unit(path, old.and_then(|t| t.get(key)), new.and_then(|t| t.get(key)), out);
        path.pop();
    }
}

fn unit(path: &mut Vec<String>, old: Option<&Value>, new: Option<&Value>, out: &mut Vec<Change>) {
    if old == new {
        return;
    }
    let keys: Vec<&str> = path.iter().map(String::as_str).collect();
    let class = match place(&keys) {
        Place::Unit(class) => class,
        // A table above some units: compare its keys, if both sides are tables.
        Place::Table if [old, new].iter().all(|v| v.is_none_or(Value::is_table)) => {
            return tables(path, old.and_then(Value::as_table), new.and_then(Value::as_table), out);
        }
        Place::Table | Place::Unknown => UNKNOWN,
    };
    out.push(Change { path: path.clone(), old: old.cloned(), new: new.cloned(), class });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff(old: &str, new: &str) -> Vec<(String, Class)> {
        let (o, n) = (toml::from_str(old).unwrap(), toml::from_str(new).unwrap());
        changes(&o, &n).iter().map(|c| (c.key(), c.class())).collect()
    }

    #[test]
    fn settings_are_compared_unit_by_unit_with_their_class() {
        let old = "model = \"a\"\n[sandbox]\nmode = \"workspace\"\nallow_read = [\"/a\"]\n[mcp.x]\ncommand = \"x\"\n";
        let new = "model = \"b\"\n[sandbox]\nmode = \"off\"\nallow_read = [\"/a\", \"/b\"]\n[mcp.x]\ncommand = \"y\"\n[mcp.\"new.one\"]\ncommand = \"z\"\n";
        let want = [
            ("mcp.\"new.one\"", Class::Grant { alone: false }),
            ("mcp.x", Class::Grant { alone: false }),
            ("model", Class::Inert),
            ("sandbox.allow_read", Class::Grant { alone: false }),
            ("sandbox.mode", Class::Grant { alone: true }),
        ];
        assert_eq!(diff(old, new), want.map(|(k, c)| (k.to_string(), c)));
    }

    #[test]
    fn direction_decides_a_list() {
        let allow = |a: &str, b: &str| {
            diff(&format!("[sandbox]\nallow_read = [{a}]\n"), &format!("[sandbox]\nallow_read = [{b}]\n"))
        };
        assert_eq!(allow("\"/a\", \"/b\"", "\"/a\""), [("sandbox.allow_read".into(), Class::Inert)]);
        assert_eq!(allow("\"/a\"", "\"/a\", \"/b\""), [("sandbox.allow_read".into(), Class::Grant { alone: false })]);
        let deny = |a: &str, b: &str| {
            diff(&format!("[permissions]\ndeny = [{a}]\n"), &format!("[permissions]\ndeny = [{b}]\n"))
        };
        assert_eq!(deny("\"shell:rm*\"", ""), [("permissions.deny".into(), Class::Grant { alone: true })]);
        assert_eq!(deny("", "\"shell:rm*\""), [("permissions.deny".into(), Class::Inert)]);
        assert_eq!(diff("[mcp.x]\ncommand = \"x\"\n", ""), [("mcp.x".into(), Class::Inert)]);
        assert_eq!(
            diff("[tools]\ndisabled = [\"web\"]\n", ""),
            [("tools.disabled".into(), Class::Grant { alone: false })]
        );
    }

    #[test]
    fn an_unknown_key_is_a_grant_compared_whole() {
        assert_eq!(diff("", "modle = \"x\"\n"), [("modle".into(), Class::Grant { alone: false })]);
        assert_eq!(diff("", "[sandbox.extra]\nx = 1\n"), [("sandbox.extra".into(), Class::Grant { alone: false })]);
        assert_eq!(diff("", "sandbox = 1\n"), [("sandbox".into(), Class::Grant { alone: false })]);
        assert!(diff("model = \"a\" # x\n", "model = \"a\"\n").is_empty());
    }
}
