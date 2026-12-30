//! `construct doctor`: probe one model on its server and say what to set.
//!
//! The design choice: it prints the settings it suggests and never writes
//! them, and it names the model before the first request, because a server
//! that loads models on demand may unload another to answer (proposal 9).

use anyhow::{Result, bail};
use construct_core::config::Config;
use construct_core::doctor::{self, Finding, Status};
use construct_core::llm::Client;

/// Probe the selected model (`--model`, else the configured one).
pub(super) async fn run(cfg: &Config, json: bool) -> Result<()> {
    let (ep, id) = (cfg.endpoint(), cfg.wire_id(&cfg.model));
    let client = Client::new(&ep, ep.require(ep.key())?)?;
    if !json {
        println!("{id}  {}  (a server that loads models on demand may take a while)", ep.base_url);
    }
    let report = doctor::run(&client, &id, cfg.max_tokens, |f| {
        if !json {
            println!("{}", line(f));
        }
    })
    .await;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        let set: Vec<&str> = report.findings.iter().filter_map(|f| f.suggest).collect();
        if !set.is_empty() {
            println!("\nsuggested, not written:\n  {}", table(cfg.provider_name().as_deref(), &id));
            for s in set {
                println!("  {s}");
            }
        }
        let (asked, read, wrote) = (report.requests, report.prompt_tokens, report.completion_tokens);
        println!("\n{asked} requests, {read} tokens in, {wrote} out");
    }
    let failed = report.findings.iter().filter(|f| f.status == Status::Fail).count();
    if failed > 0 {
        bail!("{id}: {failed} of {} checks failed", report.findings.len());
    }
    Ok(())
}

fn line(f: &Finding) -> String {
    format!("{:<10} {:<8} {}", f.probe, f.status.label(), f.detail)
}

/// The header of the model's entry in config.toml.
fn table(provider: Option<&str>, id: &str) -> String {
    match provider {
        Some(p) => format!("[providers.{p}.models.{id:?}]"),
        None => format!("[models.{id:?}]"),
    }
}
