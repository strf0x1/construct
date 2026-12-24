//! `construct secrets`: store a secret in the keyring or show which known
//! secrets resolve. The design choice: a Deck guest has no credential store,
//! so `set` fails before it reads a value rather than prompting for one.

#[derive(clap::Subcommand)]
pub(super) enum SecretsCmd {
    /// Store a secret in the OS keyring (value from stdin when omitted).
    Set { name: String, value: Option<String> },
    /// Show which known secrets resolve, and from where.
    Status,
}
use anyhow::{Result, bail};
use construct_core::secrets;
use std::io::IsTerminal;

pub(super) fn run(cmd: SecretsCmd) -> Result<()> {
    match cmd {
        SecretsCmd::Set { name, value } => {
            // Before reading a value: a Deck guest has no credential store,
            // so the command must fail at once instead of prompting.
            if secrets::managed() {
                bail!("{}", secrets::HOST_OWNED);
            }
            let value = match value {
                Some(v) => v,
                None => {
                    if std::io::stdin().is_terminal() {
                        eprint!("{name}: ");
                    }
                    let mut s = String::new();
                    std::io::stdin().read_line(&mut s)?;
                    s.trim().to_string()
                }
            };
            secrets::set(&name, &value)?;
            println!("stored {name} in the keyring");
            Ok(())
        }
        SecretsCmd::Status => {
            for status in secrets::status() {
                println!("{}", secrets::status_line(&status));
            }
            Ok(())
        }
    }
}
