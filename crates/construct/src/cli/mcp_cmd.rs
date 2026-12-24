//! `construct mcp auth <server>` and `construct mcp status`: the OAuth 2.1 /
//! PKCE browser flow for a remote HTTP MCP server, and a secret-free status
//! listing. The design choice: status reports presence/expiry only, never
//! token or secret values.

use anyhow::{Result, bail};
use construct_core::config::Config;
use construct_core::mcp::oauth;
use construct_core::secrets;
use std::time::Duration;

#[derive(clap::Args)]
pub(super) struct McpArgs {
    #[command(subcommand)]
    cmd: McpCmd,
}

#[derive(clap::Subcommand)]
enum McpCmd {
    /// Run the OAuth 2.1 / PKCE browser flow for a remote HTTP MCP server and store tokens in the keyring.
    Auth {
        /// Name of the `[mcp.<name>]` server in `config.toml`.
        server: String,
        /// Print the authorization URL without attempting to open a browser.
        #[arg(long)]
        no_browser: bool,
        /// Seconds to wait for the loopback callback before timing out.
        #[arg(long, default_value_t = 120)]
        timeout: u64,
    },
    /// List configured MCP servers and their transport/auth status (never prints token values).
    Status,
}

pub(super) async fn run(cfg: &Config, args: McpArgs) -> Result<()> {
    match args.cmd {
        McpCmd::Auth { server, no_browser, timeout } => {
            if secrets::managed() {
                bail!("{}", secrets::HOST_OWNED);
            }
            const HAS_KEYRING: bool = cfg!(feature = "keyring");
            if !HAS_KEYRING {
                bail!("{}", secrets::ENV_ONLY);
            }
            let entry = cfg.mcp.get(&server).ok_or_else(|| {
                let names = cfg.mcp.keys().cloned().collect::<Vec<_>>().join(", ");
                if names.is_empty() {
                    anyhow::anyhow!("no MCP server {server:?} configured; add one under [mcp.{server}]")
                } else {
                    anyhow::anyhow!("no MCP server {server:?} configured (configured: {names})")
                }
            })?;
            if !entry.is_http() {
                bail!("MCP server {server:?} is a stdio server; OAuth applies only to `url` servers");
            }
            let Some(oauth_cfg) = &entry.oauth else {
                bail!(
                    "MCP server {server:?} has no [mcp.{server}.oauth] config; add an [mcp.{server}.oauth] table to use OAuth"
                );
            };
            let client =
                construct_core::http::build(construct_core::http::engine().connect_timeout(Duration::from_secs(20)))?;
            let tokens =
                oauth::authorize_with_handler(&client, &server, entry, Duration::from_secs(timeout.max(1)), |url| {
                    let server = server.clone();
                    async move {
                        println!("Open this URL to authorize MCP server `{server}`:\n{url}");
                        if !no_browser && std::env::var_os("CONSTRUCT_NO_BROWSER").is_none() {
                            try_open_browser(&url);
                        }
                        Ok(())
                    }
                })
                .await?;
            oauth::save_tokens(&oauth_cfg.secret_name(&server), &tokens)?;
            println!("authenticated MCP server {server} (stored in {})", oauth_cfg.secret_name(&server));
            Ok(())
        }
        McpCmd::Status => {
            if cfg.mcp.is_empty() {
                println!("no MCP servers configured");
                return Ok(());
            }
            for (name, s) in &cfg.mcp {
                let transport = if s.is_http() { "http" } else { "stdio" };
                let auth = if let Some(o) = &s.oauth {
                    let secret = o.secret_name(name);
                    let state = match oauth::load_tokens(&secret) {
                        Some(t) if t.is_expired(oauth::now_secs()) => "expired",
                        Some(_) => "present",
                        None => "missing",
                    };
                    format!("oauth ({secret}: {state})")
                } else if let Some(secret) = s.bearer_secret.as_deref().filter(|v| !v.trim().is_empty()) {
                    format!(
                        "bearer ({secret}: {})",
                        if secrets::optional(secret).is_some() { "present" } else { "missing" }
                    )
                } else {
                    "none".to_string()
                };
                println!("{name}  {transport}  {auth}");
            }
            Ok(())
        }
    }
}

fn try_open_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let _ = url;
}
