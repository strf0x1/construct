//! The environment a sandboxed process starts with: this process's, minus
//! anything that grants authority. The design choice: removal is by name
//! pattern as well as by list, so a credential nobody declared (a CI token, a
//! deploy key) is still kept from tools.

/// Names that look like credentials. Tools never see these, whatever the mode.
pub fn is_secret_name(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    const MARKS: &[&str] = &["KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "CREDENTIAL", "AUTH", "COOKIE", "SESSION"];
    MARKS.iter().any(|m| n.contains(m))
        && !matches!(
            n.as_str(),
            "SSH_AUTH_SOCK" | "XDG_SESSION_TYPE" | "XDG_SESSION_ID" | "XDG_SESSION_CLASS" | "XDG_SESSION_DESKTOP"
        )
}

fn is_scrubbed(name: &str) -> bool {
    is_secret_name(name)
        || name == "SSH_AUTH_SOCK"
        || crate::secrets::KNOWN.iter().any(|(n, _)| *n == name)
        || crate::config::deck::CONTROL_ENV.contains(&name)
}

/// The variables `command` expands (`$NAME`, `${NAME…}`) that are set in this
/// process but kept from it. One it assigns itself is its own.
pub fn withheld(command: &str) -> Vec<String> {
    withheld_from(command, |n| std::env::var_os(n).is_some())
}

fn withheld_from(command: &str, is_set: impl Fn(&str) -> bool) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for part in command.split('$').skip(1) {
        let part = part.strip_prefix('{').unwrap_or(part);
        let name: String = part.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        let own = command.contains(&format!("{name}="));
        if !name.is_empty() && !own && !out.contains(&name) && is_scrubbed(&name) && is_set(&name) {
            out.push(name);
        }
    }
    out
}

/// Remove from `cmd`'s environment everything a tool must not inherit.
pub fn scrub_env(cmd: &mut tokio::process::Command) {
    for (k, _) in std::env::vars_os() {
        if let Some(k) = k.to_str()
            && is_scrubbed(k)
        {
            cmd.env_remove(k);
        }
    }
    // An agent with the user's ssh-agent can push anywhere the user can; one
    // with Deck's control gateway could steer tasks outside the `deck` tool.
    cmd.env_remove("SSH_AUTH_SOCK");
    for k in crate::config::deck::CONTROL_ENV {
        cmd.env_remove(k);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn withheld_names_only_variables_the_command_expands_and_lost() {
        let set = |n: &str| n != "UNSET_TOKEN";
        let of = |c: &str| withheld_from(c, set);
        assert_eq!(of("echo $KEYBOARD_LAYOUT ${API_KEY:-none} $API_KEY"), ["KEYBOARD_LAYOUT", "API_KEY"]);
        assert_eq!(of("ssh-add -l; ls $SSH_AUTH_SOCK"), ["SSH_AUTH_SOCK"]);
        assert!(of("echo $HOME $UNSET_TOKEN $1 $(date) $$").is_empty());
        assert!(of("SESSION=x; echo $SESSION").is_empty(), "the command's own");
        assert!(of("grep API_KEY src").is_empty(), "a name that is not expanded");
    }
}
