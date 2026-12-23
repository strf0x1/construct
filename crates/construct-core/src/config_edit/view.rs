//! What the model reads of `config.toml`, and putting back what it couldn't
//! see. Literal `[mcp.*].env` and `[mcp.*].headers` values are hidden, and
//! every other string passes through the session's redactor, so a credential
//! typed into the file never reaches the model.
//!
//! The design choice: the model's edit is made to this view, and a hidden or
//! redacted value it left alone is found again by its key path and written
//! back as it is on disk. One it moved or half-edited is refused, never
//! written as the placeholder.

use toml_edit::{DocumentMut, Item, Value};

/// What a hidden value reads as.
pub const HIDDEN: &str = "<hidden>";

/// One step down a TOML tree: a key, or an array index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seg {
    Key(String),
    Index(usize),
}

/// `text` as the model may see it. Text that is not TOML is shown whole,
/// redacted: it can't be edited into anything that loads anyway.
pub fn view(text: &str, redact: &dyn Fn(&str) -> String) -> String {
    let Ok(mut doc) = text.parse::<DocumentMut>() else { return redact(text) };
    walk(doc.as_item_mut(), &mut vec![], &mut |path, v| {
        let Some(s) = v.as_str() else { return };
        let shown = if hidden_at(path) { HIDDEN.to_string() } else { redact(s) };
        if shown != s {
            set_str(v, &shown);
        }
    });
    doc.to_string()
}

/// Whether the value at `path` is one the model never sees:
/// `[mcp.<name>].env.<VAR>` or `[mcp.<name>].headers.<NAME>`.
fn hidden_at(path: &[Seg]) -> bool {
    matches!(path, [Seg::Key(m), Seg::Key(_), Seg::Key(e), Seg::Key(_)] if m == "mcp" && (e == "env" || e == "headers"))
}

/// Put the values the model saw as placeholders back into `doc`, its edit
/// of `view`; `disk` is the file the view was made from. Err names a
/// placeholder that is not where the view had it.
pub fn restore(doc: &mut DocumentMut, view: &toml::Table, disk: &toml::Table) -> Result<(), String> {
    let (view, disk) = (toml::Value::Table(view.clone()), toml::Value::Table(disk.clone()));
    let mut stray = None;
    walk(doc.as_item_mut(), &mut vec![], &mut |path, v| {
        let Some(s) = v.as_str() else { return };
        let unchanged = lookup(&view, path).and_then(toml::Value::as_str) == Some(s);
        match lookup(&disk, path) {
            Some(toml::Value::String(real)) if unchanged && real != s => {
                let real = real.clone();
                set_str(v, &real);
            }
            _ if !unchanged && (s.contains(HIDDEN) || s.contains("[REDACTED")) => stray = Some(dotted(path)),
            _ => {}
        }
    });
    match stray {
        Some(key) => Err(format!(
            "{key} holds a hidden value ({HIDDEN} or [REDACTED…]) that isn't the one at that key on disk. Leave a hidden value where it is, or write the real value."
        )),
        None => Ok(()),
    }
}

/// `path` for a person: `mcp.calc.env.TOKEN`, an index as `[0]`.
pub fn dotted(path: &[Seg]) -> String {
    let mut out = String::new();
    for seg in path {
        match seg {
            Seg::Key(k) => {
                if !out.is_empty() {
                    out.push('.');
                }
                out.push_str(&key_repr(k));
            }
            Seg::Index(i) => out.push_str(&format!("[{i}]")),
        }
    }
    out
}

/// A key as TOML spells it: bare when it can be, quoted otherwise.
pub fn key_repr(k: &str) -> String {
    let bare = !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if bare { k.to_string() } else { format!("{k:?}") }
}

/// The value at `path` in `v`.
pub fn lookup<'a>(v: &'a toml::Value, path: &[Seg]) -> Option<&'a toml::Value> {
    path.iter().try_fold(v, |v, seg| match seg {
        Seg::Key(k) => v.as_table()?.get(k),
        Seg::Index(i) => v.as_array()?.get(*i),
    })
}

/// The value at key path `path` in table `t`.
pub fn lookup_keys<'a>(t: &'a toml::Table, path: &[String]) -> Option<&'a toml::Value> {
    let (first, rest) = path.split_first()?;
    rest.iter().try_fold(t.get(first)?, |v, k| v.as_table()?.get(k))
}

/// Replace a string, keeping the whitespace and comments around it.
fn set_str(v: &mut Value, s: &str) {
    let decor = v.decor().clone();
    *v = Value::from(s);
    *v.decor_mut() = decor;
}

/// Call `f` on every value under `item` (array elements and inline tables
/// included) with its path.
fn walk(item: &mut Item, path: &mut Vec<Seg>, f: &mut dyn FnMut(&[Seg], &mut Value)) {
    match item {
        Item::Value(v) => walk_value(v, path, f),
        Item::Table(t) => {
            for (k, child) in t.iter_mut() {
                path.push(Seg::Key(k.get().to_string()));
                walk(child, path, f);
                path.pop();
            }
        }
        Item::ArrayOfTables(list) => {
            for (i, t) in list.iter_mut().enumerate() {
                path.push(Seg::Index(i));
                for (k, child) in t.iter_mut() {
                    path.push(Seg::Key(k.get().to_string()));
                    walk(child, path, f);
                    path.pop();
                }
                path.pop();
            }
        }
        Item::None => {}
    }
}

fn walk_value(v: &mut Value, path: &mut Vec<Seg>, f: &mut dyn FnMut(&[Seg], &mut Value)) {
    match v {
        Value::Array(list) => {
            for (i, child) in list.iter_mut().enumerate() {
                path.push(Seg::Index(i));
                walk_value(child, path, f);
                path.pop();
            }
        }
        Value::InlineTable(t) => {
            for (k, child) in t.iter_mut() {
                path.push(Seg::Key(k.get().to_string()));
                walk_value(child, path, f);
                path.pop();
            }
        }
        _ => f(path, v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn upper(s: &str) -> String {
        s.replace("sk-live", "[REDACTED:API_KEY]")
    }

    const DISK: &str = "# mine\nmodel = \"m\" # keep\n[headers]\nAuthorization = \"Bearer sk-live\"\n[mcp.calc]\ncommand = \"calc\"\nenv = { TOKEN = \"t0p\", MODE = \"x\" }\n";

    #[test]
    fn hides_env_and_mcp_header_values_and_redacts_the_rest_keeping_comments() {
        let disk =
            format!("{DISK}[mcp.remote]\nurl = \"https://mcp.example/mcp\"\nheaders = {{ X-Api-Key = \"top-hdr\" }}\n");
        let v = view(&disk, &upper);
        assert!(v.starts_with("# mine\nmodel = \"m\" # keep\n"), "{v}");
        assert!(v.contains("Authorization = \"Bearer [REDACTED:API_KEY]\""), "{v}");
        assert!(v.contains("TOKEN = \"<hidden>\"") && v.contains("MODE = \"<hidden>\""), "{v}");
        assert!(v.contains("X-Api-Key = \"<hidden>\""), "{v}");
        assert!(!v.contains("t0p") && !v.contains("top-hdr") && !v.contains("sk-live"), "{v}");
    }

    fn restored(edited: &str) -> Result<String, String> {
        let v = view(DISK, &upper);
        let (view, disk): (toml::Table, toml::Table) = (toml::from_str(&v).unwrap(), toml::from_str(DISK).unwrap());
        let mut doc: DocumentMut = edited.replace("{view}", &v).parse().unwrap();
        restore(&mut doc, &view, &disk).map(|()| doc.to_string())
    }

    #[test]
    fn values_left_alone_come_back_and_new_ones_stay() {
        let v = view(DISK, &upper);
        let edited = v.replace("model = \"m\"", "model = \"n\"").replace("MODE = \"<hidden>\"", "MODE = \"y\"");
        let out = restored(&edited).unwrap();
        assert!(out.contains("model = \"n\" # keep"), "{out}");
        assert!(out.contains("TOKEN = \"t0p\""), "{out}");
        assert!(out.contains("MODE = \"y\""), "{out}");
        assert!(out.contains("Bearer sk-live"), "{out}");
    }

    #[test]
    fn a_placeholder_moved_to_another_key_is_refused() {
        let v = view(DISK, &upper);
        let moved = format!("{v}[mcp.other]\ncommand = \"o\"\nenv = {{ TOKEN = \"<hidden>\" }}\n");
        let err = restored(&moved).unwrap_err();
        assert!(err.starts_with("mcp.other.env.TOKEN holds a hidden value"), "{err}");
        let half = v.replace("Bearer [REDACTED:API_KEY]", "Token [REDACTED:API_KEY]");
        assert!(restored(&half).unwrap_err().starts_with("headers.Authorization"));
    }

    #[test]
    fn keys_read_as_toml_spells_them() {
        let path = [Seg::Key("models".into()), Seg::Key("gpt-4.1".into()), Seg::Index(0)];
        assert_eq!(dotted(&path), "models.\"gpt-4.1\"[0]");
    }
}
