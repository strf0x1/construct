//! Writing part of an edit: the accepted changes laid into the file on disk
//! key by key, when some of the edit was refused or denied.
//!
//! The design choice: the file is edited in place (`toml_edit`), as
//! `permission::persist` does, so the user's comments and ordering survive
//! and nothing the user didn't approve rides along with what they did.

use toml_edit::{DocumentMut, Item, Table, TableLike};

/// `disk` with the unit at each of `paths` taken from `proposed` (or removed
/// where `proposed` has none).
pub fn accepted(disk: &str, proposed: &DocumentMut, paths: &[&[String]]) -> Result<String, String> {
    let mut doc: DocumentMut = disk.parse().map_err(|e| format!("config.toml on disk doesn't parse: {e}"))?;
    for path in paths {
        let item = get(proposed.as_table(), path).cloned();
        set(doc.as_table_mut(), path, item)?;
    }
    Ok(doc.to_string())
}

fn get<'a>(table: &'a dyn TableLike, path: &[String]) -> Option<&'a Item> {
    let (first, rest) = path.split_first()?;
    let item = table.get(first)?;
    if rest.is_empty() { Some(item) } else { get(item.as_table_like()?, rest) }
}

fn set(table: &mut dyn TableLike, path: &[String], item: Option<Item>) -> Result<(), String> {
    let Some((first, rest)) = path.split_first() else { return Ok(()) };
    if rest.is_empty() {
        match (item, table.get_mut(first)) {
            // In place, so the key's comments and the value's own stay.
            (Some(mut item), Some(slot)) => {
                if let (Item::Value(old), Item::Value(new)) = (&*slot, &mut item) {
                    *new.decor_mut() = old.decor().clone();
                }
                *slot = item;
            }
            (Some(item), None) => {
                table.insert(first, item);
            }
            (None, _) => {
                table.remove(first);
            }
        }
        return Ok(());
    }
    if table.get(first).is_none() {
        if item.is_none() {
            return Ok(());
        }
        let mut t = Table::new();
        t.set_implicit(true);
        table.insert(first, Item::Table(t));
    }
    let child = table
        .get_mut(first)
        .and_then(Item::as_table_like_mut)
        .ok_or_else(|| format!("{first} in config.toml is not a table"))?;
    set(child, rest, item)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(p: &str) -> Vec<String> {
        p.split('.').map(str::to_string).collect()
    }

    #[test]
    fn only_the_accepted_units_move_and_the_users_text_stays() {
        let disk = "# mine\nmodel = \"a\" # keep\n\n[sandbox]\nmode = \"workspace\" # theirs\n";
        let proposed: DocumentMut =
            "model = \"b\"\n[sandbox]\nmode = \"off\"\nallow_read = [\"/srv\"]\n[mcp.x]\ncommand = \"x\"\n"
                .parse()
                .unwrap();
        let (model, read, mcp) = (keys("model"), keys("sandbox.allow_read"), keys("mcp.x"));
        let out = accepted(disk, &proposed, &[&model, &read, &mcp]).unwrap();
        assert!(out.starts_with("# mine\nmodel = \"b\""), "{out}");
        assert!(out.contains("mode = \"workspace\" # theirs"), "the refused change stayed out: {out}");
        let v: toml::Table = toml::from_str(&out).unwrap();
        assert_eq!(v["sandbox"]["allow_read"][0].as_str(), Some("/srv"));
        assert_eq!(v["mcp"]["x"]["command"].as_str(), Some("x"));
    }

    #[test]
    fn a_removed_unit_is_removed_and_inline_tables_are_walked() {
        let disk = "tools = { web = { search = \"ddg\" } }\n[mcp.x]\ncommand = \"x\"\n";
        let proposed: DocumentMut = "tools = { web = { search = \"exa\" } }\n".parse().unwrap();
        let out = accepted(disk, &proposed, &[&keys("mcp.x"), &keys("tools.web.search")]).unwrap();
        let v: toml::Table = toml::from_str(&out).unwrap();
        assert!(v.get("mcp").and_then(|m| m.get("x")).is_none(), "{out}");
        assert_eq!(v["tools"]["web"]["search"].as_str(), Some("exa"), "{out}");
    }
}
