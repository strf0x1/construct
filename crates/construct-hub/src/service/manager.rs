//! Per-user startup jobs for the hub. Derive the label from the canonical
//! home so independent test homes cannot stop or overwrite each other's job.
//! Use the installed executable in place, never overwrite the user's CLI.

use crate::files::Files;
use anyhow::{Context, Result, bail, ensure};
use construct_peer::{launchd, service};
use launchd::{launchctl, xml};
use service::systemctl;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

pub(super) struct Manager {
    pub path: PathBuf,
    label: String,
    domain: Option<String>,
}

impl Manager {
    pub fn new(files: &Files) -> Result<Self> {
        let home = files.home.canonicalize()?;
        let hash = format!("{:x}", Sha256::digest(home.as_os_str().as_encoded_bytes()));
        let id = hash.get(..16).context("invalid home hash")?;
        let var = |k: &str| std::env::var_os(k);
        if cfg!(target_os = "macos") {
            let layout = launchd::Layout::new(false, var)?;
            let label = format!("construct.hub.{id}");
            let path = layout.plist_dir.join(format!("{label}.plist"));
            Ok(Self { path, label, domain: Some(layout.domain()) })
        } else if cfg!(target_os = "linux") {
            let layout = service::Layout::new(false, var)?;
            let label = format!("construct-hub-{id}.service");
            Ok(Self { path: layout.unit_dir.join(&label), label, domain: None })
        } else {
            bail!("hub service installation requires macOS or Linux")
        }
    }

    pub fn write(&self, files: &Files) -> Result<()> {
        let binary = std::env::current_exe()?;
        let home = files.home.canonicalize()?;
        let path = |p: PathBuf| -> Result<String> {
            ensure!(p.is_absolute(), "expected an absolute service path");
            let s = p.into_os_string().into_string().map_err(|_| anyhow::anyhow!("expected a UTF-8 service path"))?;
            ensure!(!s.chars().any(char::is_control), "control character in service path");
            Ok(s)
        };
        let (binary, home) = (path(binary)?, path(home)?);
        let job = if self.domain.is_some() {
            let user = path(std::env::var_os("HOME").context("HOME not set")?.into())?;
            plist(&self.label, &binary, &home, &user)
        } else {
            unit(&binary, &home)
        };
        service::write_file(&self.path, &job, 0o644).with_context(|| format!("write {}", self.path.display()))
    }

    pub fn start(&self, announce: bool) -> Result<()> {
        ensure!(self.path.is_file(), "missing {}; reinstall the hub service", self.path.display());
        if let Some(domain) = &self.domain {
            let target = format!("{domain}/{}", self.label);
            launchctl(&["enable", &target])?;
            if launchctl(&["print", &target]).is_ok() {
                launchctl(&["kickstart", &target])?;
            } else {
                launchctl(&["bootstrap", domain, &self.path.display().to_string()])
                    .context("cannot load the LaunchAgent; try from a logged-in desktop session")?;
            }
            if announce {
                println!("hub starts at login");
            }
        } else {
            systemctl(false, &["daemon-reload"])?;
            systemctl(false, &["enable", "--now", &self.label])?;
            if announce {
                println!("hub starts at login, or at boot with lingering enabled (`loginctl enable-linger`)");
            }
        }
        Ok(())
    }

    pub fn restart(&self) -> Result<()> {
        ensure!(self.path.is_file(), "missing {}; reinstall the hub service", self.path.display());
        if let Some(domain) = &self.domain {
            let target = format!("{domain}/{}", self.label);
            launchctl(&["enable", &target])?;
            if launchctl(&["print", &target]).is_ok() {
                launchctl(&["kickstart", "-k", &target])?;
            } else {
                launchctl(&["bootstrap", domain, &self.path.display().to_string()])
                    .context("cannot load the LaunchAgent; try from a logged-in desktop session")?;
            }
        } else {
            systemctl(false, &["daemon-reload"])?;
            systemctl(false, &["enable", &self.label])?;
            systemctl(false, &["restart", &self.label])?;
        }
        Ok(())
    }

    pub fn stop(&self) -> Result<()> {
        if let Some(domain) = &self.domain {
            let target = format!("{domain}/{}", self.label);
            launchctl(&["disable", &target])?;
            if launchctl(&["print", &target]).is_ok() {
                launchctl(&["bootout", &target])?;
                // bootout can return before the label disappears. An
                // immediate start would kick the departing job instead of
                // bootstrapping a new one.
                let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
                while launchctl(&["print", &target]).is_ok() {
                    ensure!(std::time::Instant::now() < until, "launchd is still unloading {target}");
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        } else {
            systemctl(false, &["disable", "--now", &self.label])?;
        }
        Ok(())
    }

    pub fn remove(&self) -> Result<()> {
        if self.path.try_exists()? {
            self.stop()?;
            std::fs::remove_file(&self.path)?;
            if self.domain.is_none() {
                systemctl(false, &["daemon-reload"])?;
            }
        }
        Ok(())
    }
}

fn unit(binary: &str, home: &str) -> String {
    format!(
        "[Unit]\nDescription=Construct hub\n\n[Service]\nExecStart={} hub --managed\nEnvironment={}\n\
         Restart=on-failure\nRestartSec=5\n\n[Install]\nWantedBy=default.target\n",
        service::quote(binary),
        service::quote_value(&format!("CONSTRUCT_HOME={home}"))
    )
}

/// launchd starts jobs without a terminal type. The macOS Tailscale GUI CLI
/// exits 0 with plain text instead of JSON when `TERM` is unset, which would
/// leave a managed `--listen tailscale` hub stuck waiting for its provider.
fn plist(label: &str, binary: &str, home: &str, user: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>{label}</string>
<key>ProgramArguments</key><array>
<string>{binary}</string><string>hub</string><string>--managed</string>
</array>
<key>EnvironmentVariables</key><dict>
<key>CONSTRUCT_HOME</key><string>{home}</string>
<key>HOME</key><string>{user}</string>
<key>TERM</key><string>xterm-256color</string>
</dict>
<key>RunAtLoad</key><true/>
<key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
<key>ThrottleInterval</key><integer>5</integer>
<key>StandardErrorPath</key><string>{home}/hub.log</string>
</dict></plist>
"#,
        label = xml(label),
        binary = xml(binary),
        home = xml(home),
        user = xml(user)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_preserve_paths_and_restart_failures() {
        let job = plist("test", "/a & b", "/c <d>", "/user");
        assert!(job.contains("/a &amp; b") && job.contains("/c &lt;d&gt;/hub.log"));
        assert!(job.contains("<key>TERM</key><string>xterm-256color</string>"), "{job}");
        assert!(job.contains("SuccessfulExit</key><false/>"));
        let job = unit("/a %b", "/c $d");
        assert!(job.contains("ExecStart=\"/a %%b\" hub --managed"));
        assert!(job.contains("Environment=\"CONSTRUCT_HOME=/c $d\""));
        assert!(job.contains("Restart=on-failure"));
    }
}
