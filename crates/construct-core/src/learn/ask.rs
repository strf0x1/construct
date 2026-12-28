//! One question to the learning model that must come back as JSON. A reply
//! that can't be read is asked for once more and is then an error, never an
//! empty answer: "nothing to save" has to be something the model said, or a
//! reply cut off by its token cap looks like a session that taught nothing
//! (ADR 0106).

use crate::config::{Config, Effort};
use crate::llm::{self, Message};
use anyhow::{Result, bail};
use serde::de::DeserializeOwned;

/// Reply caps, reasoning included: at 4,000 a reasoning model could spend the
/// whole cap before its first brace (#570).
const REPLY_TOKENS: u32 = 8_000;
const MIN_REPLY_TOKENS: u32 = 3_000;

const JSON_ONLY: &str = "That reply couldn't be read as the JSON object asked for. Send the complete object and nothing else, in the format given; leave its lists empty if there is nothing to save.";

/// A small window can't spare the full cap beside a 40k-character digest.
fn reply_tokens(window: u32) -> u32 {
    (window / 4).clamp(MIN_REPLY_TOKENS, REPLY_TOKENS)
}

pub(super) async fn ask_json_usage<T: DeserializeOwned>(
    cfg: &Config,
    stage: &str,
    system: &str,
    user: &str,
) -> Result<(T, crate::event::payload::LearnUsage)> {
    let started = std::time::Instant::now();
    let ep = cfg.endpoint_for(cfg.learn_model());
    let client = llm::Client::new(&ep, ep.key())?;
    let model = cfg.wire_id(cfg.learn_model());
    let mut usage =
        crate::event::payload::LearnUsage { stage: stage.to_string(), model: model.clone(), ..Default::default() };
    let mut msgs = vec![Message::system(system), Message::user(user)];
    let mut cap = reply_tokens(cfg.context_window);
    let mut why = String::new();
    for _ in 0..2 {
        let c = client
            .complete(llm::Request {
                model: &model,
                messages: &msgs,
                tools: &[],
                max_tokens: Some(cap),
                temperature: None,
                effort: Effort::Default,
                images: false,
            })
            .await?;
        usage.calls += 1;
        usage.prompt += c.usage.prompt_tokens;
        usage.completion += c.usage.completion_tokens;
        usage.cached += c.usage.cached_tokens;
        if let Some(cost) = c.usage.cost {
            usage.cost = Some(usage.cost.unwrap_or(0.0) + cost);
        }
        let text = c.message.content.unwrap_or_default();
        match parse(&text) {
            Ok(v) => {
                usage.ms = started.elapsed().as_millis() as u64;
                return Ok((v, usage));
            }
            // Asked again as it was, with room to finish.
            Err(_) if c.finish_reason == "length" => {
                why = format!("was cut off at {cap} tokens");
                cap *= 2;
            }
            Err(e) => {
                why = format!("wasn't the JSON asked for ({e})");
                if !text.trim().is_empty() {
                    msgs.truncate(2);
                    msgs.push(Message::text("assistant", text));
                    msgs.push(Message::user(JSON_ONLY));
                }
            }
        }
    }
    usage.ms = started.elapsed().as_millis() as u64;
    let _ = usage;
    bail!("the learning model's reply {why}, twice")
}

/// The outermost `{...}` of a model's reply, which may wrap it in prose or a
/// fence.
fn parse<T: DeserializeOwned>(text: &str) -> Result<T, String> {
    let object = text.find('{').and_then(|a| text.get(a..=text.rfind('}')?)).ok_or("no object in it")?;
    serde_json::from_str(object).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn an_object_is_found_inside_prose() {
        assert_eq!(parse::<Value>("sure: {\"a\": 1} done"), Ok(json!({ "a": 1 })));
        assert_eq!(parse::<Value>("{}"), Ok(json!({})), "an empty answer is an answer");
    }

    #[test]
    fn what_cannot_be_read_is_not_an_empty_answer() {
        for bad in ["", "no json, é", "} then {", "{\"add\": [{\"text\": \"a\"}, {\"te"] {
            assert!(parse::<Value>(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_small_window_keeps_a_small_cap() {
        assert_eq!((reply_tokens(8_000), reply_tokens(16_000), reply_tokens(131_072)), (3_000, 4_000, 8_000));
    }
}
