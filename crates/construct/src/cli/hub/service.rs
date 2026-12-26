//! Hub service lifecycle CLI helpers (`install`, `uninstall`, `start`,
//! `restart`, `stop`): each maps a `HubCmd` onto `construct_hub::service`
//! (or the running hub's control socket for a foreground `stop`) and prints
//! the one confirmation line the user sees.

use super::{ask, expect_ok, status};
use anyhow::{Result, bail};
use construct_hub::control::Request;
use construct_hub::server::DEFAULT_LISTEN;
use construct_hub::{Files, service};

pub(super) async fn install(files: &Files, listen: Option<String>) -> Result<()> {
    let previous = service::Installation::load(files)?.map(|job| job.listen);
    service::install(files, listen.or(previous).unwrap_or_else(|| DEFAULT_LISTEN.into()))?;
    Ok(())
}

pub(super) async fn uninstall(files: &Files) -> Result<()> {
    service::uninstall(files)?;
    Ok(())
}

pub(super) async fn start(files: &Files) -> Result<()> {
    let current = status(files).await?;
    if current.running && !current.readiness.is_some_and(|r| r.managed) {
        bail!("stop the foreground hub before starting the service");
    }
    service::start(files)?;
    Ok(())
}

pub(super) async fn restart(files: &Files) -> Result<()> {
    let current = status(files).await?;
    if current.running && !current.readiness.is_some_and(|r| r.managed) {
        bail!("stop the foreground hub before restarting the service");
    }
    service::restart(files)?;
    println!("hub: restarting");
    Ok(())
}

pub(super) async fn stop(files: &Files) -> Result<()> {
    if status(files).await?.readiness.is_some_and(|r| r.managed) {
        service::stop(files)?;
    } else {
        expect_ok(ask(files, &Request::Stop).await?)?;
    }
    println!("hub: stopping");
    Ok(())
}
