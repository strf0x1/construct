//! MCP resources and prompts: paginated `resources/list` / `prompts/list`,
//! `resources/read` and `prompts/get`, plus the argument parsing for
//! `/mcp:<server>:<prompt>` invocations.
//!
//! The design choice: extras are fetched on demand through the same `Conn`
//! as tools, and only servers whose `initialize` advertised the capability
//! expose them, so servers without resources or prompts cost nothing.

use super::conn::MAX_PAGES;
use super::content;
use super::{Called, Manager};
use serde_json::json;
use std::collections::BTreeMap;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteResource {
    pub uri: String,
    pub name: String,
    pub description: String,
    pub mime_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePrompt {
    pub name: String,
    pub description: String,
    pub arguments: Vec<String>,
}

impl Manager {
    fn timeout(&self, server: &str) -> Duration {
        Duration::from_secs(self.server(server).map_or(300, |s| s.timeout.max(1)))
    }

    pub async fn has_resources(&self, server: &str) -> bool {
        match self.conn(server).await {
            Ok(c) => c.caps().resources,
            Err(_) => false,
        }
    }

    pub async fn has_prompts(&self, server: &str) -> bool {
        match self.conn(server).await {
            Ok(c) => c.caps().prompts,
            Err(_) => false,
        }
    }

    pub async fn list_resources(&self, server: &str) -> Result<Vec<RemoteResource>, String> {
        let conn = self.conn(server).await.map_err(|e| format!("{e:#}"))?;
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let params = cursor.as_ref().map_or(json!({}), |c| json!({ "cursor": c }));
            let res =
                conn.request("resources/list", params, self.timeout(server)).await.map_err(|e| format!("{e:#}"))?;
            out.extend(res["resources"].as_array().cloned().unwrap_or_default().into_iter().map(|r| RemoteResource {
                uri: r["uri"].as_str().unwrap_or_default().to_string(),
                name: r["name"].as_str().unwrap_or_default().to_string(),
                description: r["description"].as_str().unwrap_or_default().to_string(),
                mime_type: r["mimeType"].as_str().map(String::from),
            }));
            let next = res["nextCursor"].as_str().map(String::from);
            if next.is_none() || next == cursor {
                return Ok(out);
            }
            cursor = next;
        }
        Err("resources/list did not end".to_string())
    }

    pub async fn read_resource(&self, server: &str, uri: &str) -> Result<Called, String> {
        let conn = self.conn(server).await.map_err(|e| format!("{e:#}"))?;
        let res = conn
            .request("resources/read", json!({ "uri": uri }), self.timeout(server))
            .await
            .map_err(|e| format!("{e:#}"))?;
        let (text, images) = content::resource_contents(&res);
        Ok(Called { text, structured: None, images })
    }

    pub async fn list_prompts(&self, server: &str) -> Result<Vec<RemotePrompt>, String> {
        let conn = self.conn(server).await.map_err(|e| format!("{e:#}"))?;
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let params = cursor.as_ref().map_or(json!({}), |c| json!({ "cursor": c }));
            let res = conn.request("prompts/list", params, self.timeout(server)).await.map_err(|e| format!("{e:#}"))?;
            out.extend(res["prompts"].as_array().cloned().unwrap_or_default().into_iter().map(|p| {
                RemotePrompt {
                    name: p["name"].as_str().unwrap_or_default().to_string(),
                    description: p["description"].as_str().unwrap_or_default().to_string(),
                    arguments: p["arguments"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|a| a["name"].as_str().map(String::from))
                        .collect(),
                }
            }));
            let next = res["nextCursor"].as_str().map(String::from);
            if next.is_none() || next == cursor {
                return Ok(out);
            }
            cursor = next;
        }
        Err("prompts/list did not end".to_string())
    }

    pub async fn get_prompt(&self, server: &str, name: &str, args: BTreeMap<String, String>) -> Result<String, String> {
        let conn = self.conn(server).await.map_err(|e| format!("{e:#}"))?;
        let mut params = json!({ "name": name });
        if !args.is_empty() {
            params["arguments"] = json!(args);
        }
        let res = conn.request("prompts/get", params, self.timeout(server)).await.map_err(|e| format!("{e:#}"))?;
        Ok(content::prompt_messages(&res))
    }
}

/// Parse `/mcp:` prompt arguments: `key=value` pairs (double-quoted values
/// keep spaces), or, when no `=` appears, the whole input as the first
/// declared argument.
pub fn parse_prompt_args(raw: &str, declared: &[String]) -> BTreeMap<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return BTreeMap::new();
    }
    let mut out = BTreeMap::new();
    let mut token = String::new();
    let mut in_quotes = false;
    let mut has_token = false;
    let mut chars = trimmed.chars().peekable();
    for c in chars.by_ref() {
        match c {
            '"' => {
                in_quotes = !in_quotes;
                has_token = true;
            }
            c if c.is_whitespace() && !in_quotes => {
                if has_token {
                    if let Some((k, v)) = token.split_once('=') {
                        out.insert(k.to_string(), v.to_string());
                    }
                    token.clear();
                    has_token = false;
                }
            }
            _ => {
                token.push(c);
                has_token = true;
            }
        }
    }
    if has_token && let Some((k, v)) = token.split_once('=') {
        out.insert(k.to_string(), v.to_string());
    }
    if out.is_empty()
        && let Some(first) = declared.first()
    {
        out.insert(first.clone(), trimmed.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::parse_prompt_args;

    fn d(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_pairs_quotes_and_positional() {
        assert!(parse_prompt_args("", &d(&["topic"])).is_empty());
        let mut want = std::collections::BTreeMap::new();
        want.insert("repo".into(), "construct".into());
        want.insert("branch".into(), "main".into());
        assert_eq!(parse_prompt_args("repo=construct branch=main", &[]), want);
        assert_eq!(parse_prompt_args("query=\"two words\"", &[]).get("query").map(String::as_str), Some("two words"));
        assert_eq!(parse_prompt_args("my input", &d(&["topic"])).get("topic").map(String::as_str), Some("my input"));
    }
}
