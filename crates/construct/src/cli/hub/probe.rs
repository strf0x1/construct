//! Reading the hub status, distinguishing an unavailable socket from a stopped hub.

use anyhow::{Result, bail};
use construct_hub::Files;
use construct_hub::Status;
use construct_hub::control::{self, Request};

pub(crate) async fn status(files: &Files) -> Result<Status> {
    let socket = match files.checked_socket() {
        Ok(socket) => socket,
        Err(e) => return Status::offline_with(files, Some(format!("{e:#}"))),
    };
    match control::request(&socket, &Request::Status).await {
        Ok(Some(resp)) => match resp.status {
            Some(s) => Ok(*s),
            None => bail!("hub: {}", resp.error.unwrap_or_else(|| "no status in the reply".into())),
        },
        Ok(None) => Status::offline(files),
        Err(e) => Status::offline_with(files, Some(format!("{e:#}"))),
    }
}
