//! Remote shell command construction shared by the command and job tools.
//!
//! `run_command` is stateless (one SSH exec per call), so callers that need a
//! working directory or environment variables express them as a prefix on the
//! command string instead of relying on a persistent shell.

/// Single-quote a value for a remote POSIX shell.
pub(super) fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Build the command line for one remote exec.
///
/// `env` wraps the command in `sh -c`: a bare `env A=1 cmd "$A"` would still
/// have `$A` expanded by the *outer* shell before `env` ran, yielding an empty
/// value. The inner shell expands it after `env` has set it.
pub(super) fn build_command(command: &str, cwd: Option<&str>, env: &[(String, String)]) -> String {
    let mut prefix = String::new();
    if let Some(dir) = cwd.filter(|dir| !dir.is_empty()) {
        prefix.push_str(&format!("cd -- {} || exit 126; ", shell_quote(dir)));
    }
    if env.is_empty() {
        prefix.push_str(command);
        return prefix;
    }
    prefix.push_str("env ");
    for (name, value) in env {
        prefix.push_str(name);
        prefix.push('=');
        prefix.push_str(&shell_quote(value));
        prefix.push(' ');
    }
    prefix.push_str("sh -c ");
    prefix.push_str(&shell_quote(command));
    prefix
}

/// Environment variable names accepted by `run_command` / `run_commands` /
/// `start_job`. Rejecting odd names keeps the prefix unambiguous and prevents
/// a caller from smuggling shell syntax through the name.
pub(super) fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_quotes_are_escaped() {
        assert_eq!(shell_quote("a'b"), "'a'\\''b'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn prefix_is_only_added_when_requested() {
        assert_eq!(build_command("ls", None, &[]), "ls");
        assert_eq!(
            build_command("ls", Some("/srv"), &[]),
            "cd -- '/srv' || exit 126; ls"
        );
        assert_eq!(
            build_command("ls", None, &[("A".to_string(), "x y".to_string())]),
            "env A='x y' sh -c 'ls'"
        );
        assert_eq!(
            build_command("ls", Some("/srv"), &[("A".to_string(), "1".to_string())]),
            "cd -- '/srv' || exit 126; env A='1' sh -c 'ls'"
        );
        // The inner shell is what expands $A after env set it.
        assert_eq!(
            build_command("printf %s \"$A\"", None, &[("A".to_string(), "1".to_string())]),
            "env A='1' sh -c 'printf %s \"$A\"'"
        );
    }

    #[test]
    fn env_names_are_identifiers() {
        assert!(valid_env_name("A"));
        assert!(valid_env_name("_x1"));
        assert!(!valid_env_name("1A"));
        assert!(!valid_env_name("A-B"));
        assert!(!valid_env_name(""));
    }
}
