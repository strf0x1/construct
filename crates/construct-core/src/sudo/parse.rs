//! Strict `sudo` argument parser and flag allowlist (#519, ADR 0091).
//!
//! The design choice: parse all sudo options before the command explicitly so
//! interactive/ambiguous flags (`-i`, `-s`, `-b`, `-v`, `-e`, `sudoedit`,
//! `-A`, `-p`, `-n`, `-K`, and unknown options) are rejected before prompting,
//! while safe flags (`-u`, `-g`, `-H`, `-E`, `-P`, `-k`, `-S`) are placed
//! before `--` and the target command and its args are strictly isolated after
//! `--` alongside mandatory `-S -k -p <sentinel>`.

/// Validated `sudo` invocation ready for TUI approval and host execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    pub target_user: Option<String>,
    pub target_group: Option<String>,
    pub set_home: bool,
    pub preserve_env: bool,
    pub preserve_groups: bool,
    /// Exact command and arguments that will follow `--`.
    pub command: Vec<String>,
}

impl Parsed {
    /// Build the exact `argv` passed directly to `/usr/bin/sudo` via `execve`.
    /// Always starts with `-S -k -p <sentinel>` so credential caching is never
    /// reused and the sentinel prompt can be stripped and detected reliably.
    pub fn host_argv(&self, sentinel: &str) -> Vec<String> {
        let mut out = vec!["-S".into(), "-k".into(), "-p".into(), sentinel.into()];
        if let Some(user) = &self.target_user {
            out.push("-u".into());
            out.push(user.clone());
        }
        if let Some(group) = &self.target_group {
            out.push("-g".into());
            out.push(group.clone());
        }
        if self.set_home {
            out.push("-H".into());
        }
        if self.preserve_env {
            out.push("-E".into());
        }
        if self.preserve_groups {
            out.push("-P".into());
        }
        out.push("--".into());
        out.extend(self.command.iter().cloned());
        out
    }
}

/// Parse `sudo` (or `sudoedit`) arguments, returning a clear model-facing
/// error for rejected interactive/ambiguous flags or missing commands.
pub fn parse(program: &str, argv: &[String]) -> Result<Parsed, String> {
    if program == "sudoedit" {
        return Err(
            "construct sudo broker: `sudoedit` (`-e`) is not supported (interactive editors cannot run over a non-TTY pipe)"
                .into(),
        );
    }

    let mut out = Parsed {
        target_user: None,
        target_group: None,
        set_home: false,
        preserve_env: false,
        preserve_groups: false,
        command: Vec::new(),
    };

    let mut i = 0;
    while i < argv.len() {
        let arg = &argv[i];
        if arg == "--" {
            out.command.extend(argv[i + 1..].iter().cloned());
            break;
        }
        if !arg.starts_with('-') || arg == "-" {
            out.command.extend(argv[i..].iter().cloned());
            break;
        }
        if let Some(long) = arg.strip_prefix("--") {
            i = parse_long(long, argv, i, &mut out)?;
        } else {
            i = parse_short(arg, argv, i, &mut out)?;
        }
    }

    if out.command.is_empty() {
        return Err("construct sudo broker: a command is required (e.g. `sudo <command> [args...]`)".into());
    }
    Ok(out)
}

fn parse_long(long: &str, argv: &[String], idx: usize, out: &mut Parsed) -> Result<usize, String> {
    let (name, inline) = match long.split_once('=') {
        Some((k, v)) => (k, Some(v)),
        None => (long, None),
    };
    match name {
        "login" => Err(rejected("-i / --login", "interactive login shells cannot run over a non-TTY pipe")),
        "shell" => Err(rejected("-s / --shell", "interactive shells cannot run over a non-TTY pipe")),
        "background" => Err(rejected("-b / --background", "background sudo commands are not supported")),
        "validate" => Err(rejected("-v / --validate", "credential caching is disabled; construct always uses -k")),
        "edit" => Err(rejected("-e / --edit", "interactive editors cannot run over a non-TTY pipe")),
        "askpass" => Err(rejected("-A / --askpass", "passwords are entered through the TUI dialog")),
        "prompt" => Err(rejected("-p / --prompt", "construct controls the sudo prompt internally")),
        "non-interactive" => {
            Err(rejected("-n / --non-interactive", "construct always authenticates interactively with -k"))
        }
        "remove-timestamp" => {
            Err(rejected("-K / --remove-timestamp", "construct always uses -k and never caches credentials"))
        }
        "list" => Err(rejected("-l / --list", "sudo -l is not supported through the broker")),
        "user" => {
            let (val, next) = take_value("--user", inline, argv, idx)?;
            out.target_user = Some(val);
            Ok(next)
        }
        "group" => {
            let (val, next) = take_value("--group", inline, argv, idx)?;
            out.target_group = Some(val);
            Ok(next)
        }
        "set-home" => {
            reject_inline("--set-home", inline)?;
            out.set_home = true;
            Ok(idx + 1)
        }
        "preserve-env" => {
            reject_inline("--preserve-env", inline)?;
            out.preserve_env = true;
            Ok(idx + 1)
        }
        "preserve-groups" => {
            reject_inline("--preserve-groups", inline)?;
            out.preserve_groups = true;
            Ok(idx + 1)
        }
        "reset-timestamp" | "stdin" => {
            reject_inline(name, inline)?;
            Ok(idx + 1)
        }
        _ => Err(format!("construct sudo broker: unsupported sudo option `--{name}`")),
    }
}

fn parse_short(arg: &str, argv: &[String], idx: usize, out: &mut Parsed) -> Result<usize, String> {
    let chars: Vec<(usize, char)> = arg.char_indices().skip(1).collect();
    for (pos, (byte_idx, ch)) in chars.iter().enumerate() {
        match ch {
            'i' => return Err(rejected("-i", "interactive login shells cannot run over a non-TTY pipe")),
            's' => return Err(rejected("-s", "interactive shells cannot run over a non-TTY pipe")),
            'b' => return Err(rejected("-b", "background sudo commands are not supported")),
            'v' => return Err(rejected("-v", "credential caching is disabled; construct always uses -k")),
            'e' => return Err(rejected("-e", "interactive editors cannot run over a non-TTY pipe")),
            'A' => return Err(rejected("-A", "passwords are entered through the TUI dialog")),
            'p' => return Err(rejected("-p", "construct controls the sudo prompt internally")),
            'n' => return Err(rejected("-n", "construct always authenticates interactively with -k")),
            'K' => return Err(rejected("-K", "construct always uses -k and never caches credentials")),
            'l' => return Err(rejected("-l", "sudo -l is not supported through the broker")),
            'H' => out.set_home = true,
            'E' => out.preserve_env = true,
            'P' => out.preserve_groups = true,
            'k' | 'S' => {}
            'u' | 'g' => {
                let rest = arg.get(byte_idx + ch.len_utf8()..).unwrap_or("");
                let flag = if *ch == 'u' { "-u" } else { "-g" };
                let (val, next) = if !rest.is_empty() {
                    (rest.to_string(), idx + 1)
                } else {
                    let Some(next_val) = argv.get(idx + 1).filter(|s| !s.is_empty()) else {
                        return Err(format!("construct sudo broker: `{flag}` requires a value"));
                    };
                    (next_val.clone(), idx + 2)
                };
                if *ch == 'u' {
                    out.target_user = Some(val);
                } else {
                    out.target_group = Some(val);
                }
                // Consumed the rest of this bundled token (if any) or the next arg.
                let _ = pos;
                return Ok(next);
            }
            other => return Err(format!("construct sudo broker: unsupported sudo option `-{other}`")),
        }
    }
    Ok(idx + 1)
}

fn take_value(flag: &str, inline: Option<&str>, argv: &[String], idx: usize) -> Result<(String, usize), String> {
    if let Some(v) = inline {
        if v.is_empty() {
            return Err(format!("construct sudo broker: `{flag}` requires a non-empty value"));
        }
        return Ok((v.to_string(), idx + 1));
    }
    let Some(v) = argv.get(idx + 1).filter(|s| !s.is_empty()) else {
        return Err(format!("construct sudo broker: `{flag}` requires a value"));
    };
    Ok((v.clone(), idx + 2))
}

fn reject_inline(flag: &str, inline: Option<&str>) -> Result<(), String> {
    if inline.is_some() {
        return Err(format!("construct sudo broker: `{flag}` does not take a value"));
    }
    Ok(())
}

fn rejected(flag: &str, why: &str) -> String {
    format!("construct sudo broker: `{flag}` is not supported ({why})")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|x| (*x).to_string()).collect()
    }

    #[test]
    fn parses_plain_command_and_always_passes_k_and_separator() {
        let p = parse("sudo", &s(&["apt-get", "update"])).unwrap();
        assert_eq!(p.target_user, None);
        assert_eq!(p.command, s(&["apt-get", "update"]));
        assert_eq!(p.host_argv("SENT"), s(&["-S", "-k", "-p", "SENT", "--", "apt-get", "update"]));
    }

    #[test]
    fn parses_target_user_group_and_safe_flags() {
        let p = parse("sudo", &s(&["-u", "www-data", "-g", "staff", "-HE", "--", "ls", "-i", "-s"])).unwrap();
        assert_eq!(p.target_user.as_deref(), Some("www-data"));
        assert_eq!(p.target_group.as_deref(), Some("staff"));
        assert!(p.set_home && p.preserve_env);
        // Flags after `--` belong to the target command, not sudo.
        assert_eq!(p.command, s(&["ls", "-i", "-s"]));
        assert_eq!(
            p.host_argv("SENT"),
            s(&["-S", "-k", "-p", "SENT", "-u", "www-data", "-g", "staff", "-H", "-E", "--", "ls", "-i", "-s"])
        );
    }

    #[test]
    fn parses_attached_and_long_user_flags() {
        let p1 = parse("sudo", &s(&["-upostgres", "psql", "-c", "select 1"])).unwrap();
        assert_eq!(p1.target_user.as_deref(), Some("postgres"));
        assert_eq!(p1.command, s(&["psql", "-c", "select 1"]));

        let p2 = parse("sudo", &s(&["--user=nobody", "id"])).unwrap();
        assert_eq!(p2.target_user.as_deref(), Some("nobody"));
        assert_eq!(p2.command, s(&["id"]));
    }

    #[test]
    fn rejects_interactive_ambiguous_and_prompt_override_flags() {
        for bad in [
            vec!["-i"],
            vec!["--login"],
            vec!["-s"],
            vec!["--shell"],
            vec!["-b", "echo", "hi"],
            vec!["--background", "echo", "hi"],
            vec!["-v"],
            vec!["--validate"],
            vec!["-e", "/etc/hosts"],
            vec!["--edit", "/etc/hosts"],
            vec!["-iu", "root"],
            vec!["-ks"],
            vec!["-A", "id"],
            vec!["-p", "fake:", "id"],
            vec!["-n", "true"],
            vec!["-K"],
            vec![],
            vec!["--"],
            vec!["-k"],
        ] {
            let err = parse("sudo", &s(&bad)).unwrap_err();
            assert!(err.contains("construct sudo broker:"), "bad={bad:?}: {err}");
        }
        let err = parse("sudoedit", &s(&["/etc/hosts"])).unwrap_err();
        assert!(err.contains("sudoedit"), "{err}");
    }
}
