//! Opt-in hub startup (#528). A user job names one canonical home. The
//! private installation record pins its controller identity and symbolic
//! listener, so a restart never inherits a different shell's listen override.

mod manager;

use crate::files::Files;
pub use crate::files::Installation;
use crate::lock;
use crate::registry::Registry;
use crate::tailnet;
use anyhow::{Context, Result, bail, ensure};
use construct_peer::service;
use manager::Manager;

/// Validate syntax without resolving a hostname or requiring the network.
pub(crate) fn validate(spec: &str) -> Result<()> {
    let port = if let Some(p) = tailnet::listen_port(spec, tailnet::DEFAULT_PORT) {
        p?
    } else {
        let (host, port) = spec.rsplit_once(':').context("expected host:port or tailscale[:port]")?;
        ensure!(
            spec.parse::<std::net::SocketAddr>().is_ok()
                || (!host.is_empty()
                    && host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))),
            "invalid hub listener; use host:port or tailscale[:port]"
        );
        port.parse::<u16>().context("invalid hub port")?
    };
    ensure!(port != 0, "a managed hub needs a stable, nonzero port");
    Ok(())
}

/// Refuse to take over a foreground hub. Reinstall after stopping the
/// previous service to change its address or executable.
pub fn install(files: &Files, listen: String) -> Result<()> {
    validate(&listen)?;
    let manager = Manager::new(files)?;
    files.checked_socket()?;
    {
        let _instance = lock::acquire(&files.lock()).context("stop the hub before installing")?;
        if files.public_key()?.is_none() && !Registry::load(&files.registry())?.peers().is_empty() {
            bail!("hub.key missing for existing peers; restore it before installing");
        }
        let key = files.keypair()?;
        let install = Installation { listen, key: key.public().to_hex() };
        manager.write(files)?;
        service::write_file(&files.service(), &serde_json::to_string_pretty(&install)?, 0o600)?;
    }
    manager.start(true)?;
    println!("installed {}. Check `construct hub status` for listener readiness.", manager.path.display());
    Ok(())
}

pub fn start(files: &Files) -> Result<()> {
    start_with(files, true)
}

/// Start the installed job without writing to the terminal, for the TUI's
/// explicit start action (#529).
pub fn start_quiet(files: &Files) -> Result<()> {
    start_with(files, false)
}

pub fn restart(files: &Files) -> Result<()> {
    let install = Installation::required(files)?;
    validate(&install.listen)?;
    install.identity(files)?;
    Manager::new(files)?.restart()
}

fn start_with(files: &Files, announce: bool) -> Result<()> {
    let install = Installation::required(files)?;
    validate(&install.listen)?;
    install.identity(files)?;
    Manager::new(files)?.start(announce)
}

/// Disable autostart before stopping, even when the service has crashed
/// and there is no control socket to answer us.
pub fn stop(files: &Files) -> Result<()> {
    Manager::new(files)?.stop()
}

pub fn uninstall(files: &Files) -> Result<()> {
    let manager = Manager::new(files)?;
    if !manager.path.try_exists()? && !files.service().try_exists()? {
        return Ok(());
    }
    manager.remove()?;
    if files.service().try_exists()? {
        std::fs::remove_file(files.service())?;
    }
    println!("removed the hub service; the key and peer registry remain");
    Ok(())
}
