//! Writing an approval into `config.toml`, so the next session starts with it.
//!
//! Edited in place (`toml_edit`), not re-serialized: the file is the user's,
//! comments and ordering included, and a prompt must not rewrite more of it
//! than the one entry it adds.

use crate::config::WakeTriggerConfig;
use crate::home::{Paths, write_atomic};
use anyhow::{Context, Result, bail};
use std::path::Path;
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, Value};

/// `p` as it should read in the file: `~/…` under $HOME.
fn tilde(p: &Path) -> String {
    match std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .and_then(|h| p.strip_prefix(&h).ok().map(|r| r.to_path_buf()))
    {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => p.display().to_string(),
    }
}

/// Add `value` to the string array `table.key` (`table` is a path of table
/// names, `["sandbox"]`), creating what is missing. Already there: nothing changes.
fn add(paths: &Paths, table: &[&str], key: &str, value: &str) -> Result<()> {
    let file = paths.config();
    let mut doc = read(&file)?;
    let mut cur: &mut Table = doc.as_table_mut();
    for (depth, name) in table.iter().enumerate() {
        let item = cur.entry(name).or_insert_with(|| {
            let mut t = Table::new();
            t.set_implicit(depth + 1 < table.len());
            Item::Table(t)
        });
        let Some(next) = item.as_table_mut() else { bail!("{}: [{}] is not a table", file.display(), table.join(".")) };
        cur = next;
    }
    let item = cur.entry(key).or_insert(Item::Value(Value::Array(Array::new())));
    let Some(list) = item.as_array_mut() else { bail!("{}: {} is not a list", file.display(), key) };
    if !list.iter().any(|v| v.as_str() == Some(value)) {
        list.push(value);
    }
    write_atomic(&file, doc.to_string().as_bytes())
}

/// `config.toml` as a document, empty when there is none yet.
fn read(file: &Path) -> Result<DocumentMut> {
    let text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
    };
    text.parse().with_context(|| format!("parsing {}", file.display()))
}

/// Append `trigger` as a `[[wakes]]` entry, the approved half of the `wake`
/// tool's persistent create (#421). A name already there is refused, never
/// overwritten: the operator's entry wins.
pub fn add_wake(paths: &Paths, trigger: &WakeTriggerConfig) -> Result<()> {
    let file = paths.config();
    let mut doc = read(&file)?;
    let entry: DocumentMut = toml::to_string(trigger)?.parse().context("serializing the wake")?;
    let item = doc.entry("wakes").or_insert(Item::ArrayOfTables(ArrayOfTables::new()));
    let Some(list) = item.as_array_of_tables_mut() else { bail!("{}: wakes is not a [[wakes]] list", file.display()) };
    if list.iter().any(|t| t.get("name").and_then(Item::as_str) == Some(trigger.name.as_str())) {
        bail!("{} already has a wake named {:?}", file.display(), trigger.name);
    }
    list.push(entry.as_table().clone());
    write_atomic(&file, doc.to_string().as_bytes())
}

/// The session's agent may reach `p`: `[sandbox] allow_read` / `allow_write`.
pub fn allow_path(paths: &Paths, write: bool, p: &Path) -> Result<()> {
    let key = if write { "allow_write" } else { "allow_read" };
    add(paths, &["sandbox"], key, &tilde(p))
}

/// Remember a scoped GitHub broker grant in `[github] allow` (#496).
pub fn allow_github(paths: &Paths, grant: &str) -> Result<()> {
    add(paths, &["github"], "allow", grant)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(tag: &str) -> Paths {
        let dir = std::env::temp_dir().join(format!("construct-persist-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Paths { home: dir }
    }

    #[test]
    fn a_wake_is_appended_once_and_reads_back() {
        let paths = home("wake");
        std::fs::write(paths.config(), "# mine\nmodel = \"m\"\n").unwrap();
        let t = WakeTriggerConfig {
            name: "tick".into(),
            kind: "timer".into(),
            every: Some("5m".into()),
            ..Default::default()
        };
        add_wake(&paths, &t).unwrap();
        assert!(add_wake(&paths, &t).unwrap_err().to_string().contains("already has a wake named"));
        let text = std::fs::read_to_string(paths.config()).unwrap();
        assert!(text.starts_with("# mine\nmodel = \"m\"\n"), "{text}");
        #[derive(serde::Deserialize)]
        struct F {
            wakes: Vec<WakeTriggerConfig>,
        }
        let f: F = toml::from_str(&text).unwrap();
        assert_eq!(f.wakes, vec![t]);
    }

    #[test]
    fn an_entry_is_added_without_touching_the_rest_of_the_file() {
        let paths = home("sandbox");
        std::fs::write(
            paths.config(),
            "# mine\nmodel = \"m\"\n\n[sandbox]\nmode = \"workspace\" # keep\nallow_read = [\"~/a\"]\n",
        )
        .unwrap();
        allow_path(&paths, false, Path::new("/srv/data")).unwrap();
        allow_path(&paths, false, Path::new("/srv/data")).unwrap();
        allow_path(&paths, true, Path::new("/srv/out")).unwrap();
        let text = std::fs::read_to_string(paths.config()).unwrap();
        assert!(text.starts_with("# mine\nmodel"), "{text}");
        assert!(text.contains("mode = \"workspace\" # keep"), "{text}");
        let cfg: toml::Value = toml::from_str(&text).unwrap();
        assert_eq!(cfg["sandbox"]["allow_read"].as_array().unwrap().len(), 2, "no duplicate: {text}");
        assert_eq!(cfg["sandbox"]["allow_write"][0].as_str(), Some("/srv/out"));
    }

    #[test]
    fn a_missing_file_is_created() {
        let paths = home("missing");
        allow_path(&paths, false, Path::new("/srv/x")).unwrap();
        let cfg: toml::Value = toml::from_str(&std::fs::read_to_string(paths.config()).unwrap()).unwrap();
        assert_eq!(cfg["sandbox"]["allow_read"][0].as_str(), Some("/srv/x"));
    }

    #[test]
    fn paths_under_home_are_written_with_a_tilde() {
        let h = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
        assert_eq!(tilde(&h.join(".aws/config")), "~/.aws/config");
        assert_eq!(tilde(Path::new("/srv/x")), "/srv/x");
    }
}
