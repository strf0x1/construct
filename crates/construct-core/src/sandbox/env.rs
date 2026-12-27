//! The environment a sandboxed process starts with: this process's, minus
//! anything that grants authority. The design choice: a variable is judged by
//! its name and by its value, so a credential nobody declared (a CI token, a
//! deploy key) is still kept from tools, and `[sandbox] allow_env` is the one
//! way past that (ADR 0105).

use crate::config::never_passed;

/// Marks nothing harmless carries, wherever they are in a name: `PGPASSWORD`
/// has no word to split on.
const ANYWHERE: &[&str] = &["SECRET", "PASSWORD", "PASSWD", "PASSPHRASE", "CREDENTIAL"];
/// Marks that must be a whole word, because they begin ordinary ones
/// (`AUTHOR`, `KEYBOARD`, `TOKENIZERS`).
const WORDS: &[&str] = &["KEYS", "AUTH", "OAUTH", "AUTHORIZATION", "COOKIES", "SESSION", "SESSIONS", "PAT"];
/// Words for a way in rather than a value: a keyring's socket, an X display's
/// cookie file.
const HANDLES: &[&str] = &["KEYRING", "KEYCHAIN", "KEYSTORE", "XAUTHORITY"];
/// Marks a word may end with: `APIKEY`, `GHTOKEN`.
const ENDINGS: &[&str] = &["KEY", "TOKEN", "COOKIE"];
/// Too short to mean a password except as the last of several words:
/// `DB_PASS` and `MYSQL_PWD`, but never `PWD`.
const LAST: &[&str] = &["PASS", "PWD"];
/// Names that match and only describe the desktop or terminal.
const HARMLESS: &[&str] = &[
    "XDG_SESSION_TYPE",
    "XDG_SESSION_ID",
    "XDG_SESSION_CLASS",
    "XDG_SESSION_DESKTOP",
    "DESKTOP_SESSION",
    "TERM_SESSION_ID",
];

fn is_secret_name(name: &str, value: &str) -> bool {
    let name = name.to_ascii_uppercase();
    if HARMLESS.contains(&name.as_str()) {
        return false;
    }
    let words: Vec<&str> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .map(|w| w.trim_end_matches(|c: char| c.is_ascii_digit()))
        .filter(|w| !w.is_empty())
        .collect();
    let counts = !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit());
    ANYWHERE.iter().any(|m| name.contains(m))
        || words.iter().any(|w| WORDS.contains(w) || HANDLES.contains(w) || ENDINGS.iter().any(|e| w.ends_with(e)))
        // `MAX_TOKENS=4096` is a count, `DEPLOY_TOKENS=…` is not.
        || (words.contains(&"TOKENS") && !counts)
        || (words.len() > 1 && words.last().is_some_and(|w| LAST.contains(w)))
}

/// Whether `value` is a credential whatever its variable is called. A proxy's
/// password is let through: without it no command reaches the network.
fn is_secret_value(name: &str, value: &str) -> bool {
    if name.to_ascii_uppercase().ends_with("_PROXY") {
        return false;
    }
    crate::guard::is_credential(value)
        || (value.len() >= 8 && crate::secrets::resolved().iter().any(|(_, secret)| secret == value))
}

fn is_withheld(name: &str, value: &str, allow: &[String]) -> bool {
    if never_passed(name) {
        return true;
    }
    if allow.iter().any(|a| a == name) {
        return false;
    }
    crate::secrets::KNOWN.iter().any(|(n, _)| *n == name) || is_secret_name(name, value) || is_secret_value(name, value)
}

/// The variables `command` expands (`$NAME`, `${NAME…}`) that are set in this
/// process but kept from it. One it assigns itself is its own.
pub fn withheld(command: &str, allow: &[String]) -> Vec<String> {
    withheld_from(command, allow, |n| std::env::var_os(n).map(|v| v.to_string_lossy().into_owned()))
}

fn withheld_from(command: &str, allow: &[String], value_of: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for part in command.split('$').skip(1) {
        let part = part.strip_prefix('{').unwrap_or(part);
        let name: String = part.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        let own = command.contains(&format!("{name}="));
        if !name.is_empty()
            && !own
            && !out.contains(&name)
            && value_of(&name).is_some_and(|value| is_withheld(&name, &value, allow))
        {
            out.push(name);
        }
    }
    out
}

/// The name of every variable in this process that commands don't get, sorted.
pub fn all_withheld(allow: &[String]) -> Vec<String> {
    let mut out: Vec<String> = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v)))
        .filter(|(k, v)| is_withheld(k, &v.to_string_lossy(), allow))
        .map(|(k, _)| k)
        .collect();
    out.sort();
    out
}

/// The session's redactor for `cwd`. It also hides the values `allow` lets
/// through: commands get them, the model does not.
pub fn redactor(cwd: &std::path::Path, allow: &[String]) -> crate::guard::Redactor {
    let passed = allow
        .iter()
        .filter_map(|n| Some((n.clone(), std::env::var(n).ok()?)))
        .filter(|(n, v)| is_withheld(n, v, &[]) && !is_withheld(n, v, allow))
        .collect();
    crate::guard::Redactor::with_extra(Some(cwd.to_path_buf()), passed)
}

/// Remove from `cmd`'s environment everything a tool must not inherit, but
/// for the names in `allow`.
pub fn scrub_env(cmd: &mut tokio::process::Command, allow: &[String]) {
    for name in all_withheld(allow) {
        cmd.env_remove(name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(name: &str, value: &str) -> bool {
        is_withheld(name, value, &[])
    }

    #[test]
    fn names_that_say_credential_are_withheld() {
        for name in [
            "API_KEY",
            "OPENAIKEY",
            "AWS_ACCESS_KEY_ID",
            "GH_TOKEN",
            "GHTOKEN",
            "TOKEN2",
            "npm_config__authToken",
            "PGPASSWORD",
            "MYSQL_PWD",
            "DB_PASS",
            "GPG_PASSPHRASE",
            "CLIENTSECRET",
            "BASIC_AUTH",
            "ITERM2_COOKIE",
            "AZURE_PAT",
            "DEPLOY_TOKENS",
            "GOOGLE_APPLICATION_CREDENTIALS",
            "SSH_AUTH_SOCK",
            "DBUS_SESSION_BUS_ADDRESS",
            "GNOME_KEYRING_CONTROL",
            "XAUTHORITY",
            "DECK_CONTROL_URL",
        ] {
            assert!(kept(name, "plain-value"), "{name} should be withheld");
        }
    }

    #[test]
    fn ordinary_names_that_only_contain_a_mark_pass() {
        for (name, value) in [
            ("KEYBOARD_LAYOUT", "us"),
            ("KEYMAP", "us"),
            ("TOKENIZERS_PARALLELISM", "false"),
            ("MAX_TOKENS", "4096"),
            ("GIT_AUTHOR_NAME", "Ada"),
            ("DESKTOP_SESSION", "plasma"),
            ("XDG_SESSION_TYPE", "wayland"),
            ("GOAUTH", "off"),
            ("COOKIECUTTER_CONFIG", "/c.yml"),
            ("PWD", "/work"),
            ("OLDPWD", "/"),
            ("PATH", "/bin"),
            ("SSH_ASKPASS", "/usr/bin/ask"),
            ("COMPASS", "n"),
        ] {
            assert!(!kept(name, value), "{name} should pass");
        }
    }

    #[test]
    fn a_credential_is_withheld_whatever_it_is_called() {
        for value in [
            "ghp_abcdefghijklmnopqrstuvwxyz0123",
            "postgres://app:Hunter2pass@db.internal:5432/app",
            "-----BEGIN OPENSSH PRIVATE KEY-----\nabc",
        ] {
            assert!(kept("PLAIN_NAME", value), "{value}");
        }
        for value in ["postgres://app@db.internal/app", "https://example.com:8080/a@b", "sk-short", ""] {
            assert!(!kept("PLAIN_NAME", value), "{value}");
        }
        for name in ["HTTPS_PROXY", "http_proxy"] {
            assert!(!kept(name, "http://me:Hunter2pass@proxy:3128"), "{name}: commands need it to reach the network");
        }
    }

    #[test]
    fn allow_env_lets_a_name_through_but_never_a_handle() {
        let allow = ["NPM_TOKEN".to_string(), "DATABASE_URL".into(), "SSH_AUTH_SOCK".into()];
        assert!(!is_withheld("NPM_TOKEN", "npm_abcdefghijklmnopqrstuvwxyz", &allow));
        assert!(!is_withheld("DATABASE_URL", "postgres://a:Hunter2@db/x", &allow));
        assert!(is_withheld("OTHER_NPM_TOKEN", "x", &allow), "exact names only");
        assert!(is_withheld("SSH_AUTH_SOCK", "/run/agent", &allow));
    }

    #[test]
    fn withheld_names_only_variables_the_command_expands_and_lost() {
        let of = |c: &str| withheld_from(c, &[], |n| (n != "UNSET_TOKEN").then(|| "x".into()));
        assert_eq!(of("echo $GIT_AUTHOR_NAME ${API_KEY:-none} $API_KEY"), ["API_KEY"]);
        assert_eq!(of("ssh-add -l; ls $SSH_AUTH_SOCK"), ["SSH_AUTH_SOCK"]);
        assert!(of("echo $HOME $UNSET_TOKEN $1 $(date) $$").is_empty());
        assert!(of("SESSION=x; echo $SESSION").is_empty(), "the command's own");
        assert!(of("grep API_KEY src").is_empty(), "a name that is not expanded");
    }
}
