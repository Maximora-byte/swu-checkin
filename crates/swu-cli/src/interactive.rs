//! Terminal-safe credential prompts and path expansion helpers.

use std::env;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

use swu_core::service::TokenStore;
use swu_platform::token_store::FileTokenStore;

pub(crate) struct Credentials {
    pub(crate) username: String,
    pub(crate) password: String,
    pub(crate) auth_token: Option<String>,
    pub(crate) cached_token: Option<String>,
}

pub(crate) fn expand_tilde(path: &Path) -> PathBuf {
    expand_tilde_with(path, env::home_dir().as_deref())
}

pub(crate) fn expand_tilde_with(path: &Path, home_dir: Option<&Path>) -> PathBuf {
    if let Ok(rest) = path.strip_prefix("~")
        && let Some(home) = home_dir
    {
        return home.join(rest);
    }
    path.to_path_buf()
}

pub(crate) fn prompt_hidden(prompt: &str) -> Option<String> {
    io::stdin()
        .is_terminal()
        .then(|| rpassword::prompt_password(prompt).ok())
        .flatten()
        .filter(|value| !value.is_empty())
}

pub(crate) fn read_username(json_output: bool) -> String {
    let env_username = env::var("SWUDK_USERNAME").ok();
    let is_tty = io::stdin().is_terminal();
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut stdout = io::stdout();
    let mut stderr = io::stderr();
    read_username_with(
        env_username.as_deref(),
        is_tty,
        json_output,
        &mut reader,
        &mut stdout,
        &mut stderr,
    )
}

pub(crate) fn read_username_with(
    env_username: Option<&str>,
    is_tty: bool,
    json_output: bool,
    reader: &mut dyn BufRead,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> String {
    if let Some(value) = env_username
        && !value.trim().is_empty()
    {
        return value.trim().to_owned();
    }
    if !is_tty {
        return String::new();
    }
    if json_output {
        let _ = write!(err, "校园网账号：");
        let _ = err.flush();
    } else {
        let _ = write!(out, "校园网账号：");
        let _ = out.flush();
    }
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return String::new();
    }
    line.trim().to_owned()
}

pub(crate) fn cached_token_for(user: &str, store: Option<&dyn TokenStore>) -> Option<String> {
    if user.is_empty() {
        return None;
    }
    let store = store?;
    match store.get(user) {
        Ok(Some(record)) if record.student_id == user => Some(record.token),
        _ => None,
    }
}

pub(crate) fn read_credentials(json_output: bool, allow_token_only: bool) -> Credentials {
    let env_username = env::var("SWUDK_USERNAME").ok();
    let env_password = env::var("SWUDK_PASSWORD").ok();
    let env_auth_token = env::var("SWUDK_AUTH_TOKEN").ok();
    let is_tty = io::stdin().is_terminal();
    let file_store = if allow_token_only {
        FileTokenStore::default_location().ok()
    } else {
        None
    };
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut stdout = io::stdout();
    let mut stderr = io::stderr();
    let mut prompt = |label: &str| prompt_hidden(label);
    read_credentials_with(
        env_username.as_deref(),
        env_password.as_deref(),
        env_auth_token.as_deref(),
        is_tty,
        json_output,
        allow_token_only,
        file_store.as_ref().map(|s| s as &dyn TokenStore),
        &mut reader,
        &mut stdout,
        &mut stderr,
        &mut prompt,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn read_credentials_with(
    env_username: Option<&str>,
    env_password: Option<&str>,
    env_auth_token: Option<&str>,
    is_tty: bool,
    json_output: bool,
    allow_token_only: bool,
    token_store: Option<&dyn TokenStore>,
    reader: &mut dyn BufRead,
    out: &mut dyn Write,
    err: &mut dyn Write,
    password_prompt: &mut dyn FnMut(&str) -> Option<String>,
) -> Credentials {
    let username = read_username_with(env_username, is_tty, json_output, reader, out, err);
    let auth_token = if allow_token_only {
        env_auth_token.filter(|s| !s.is_empty()).map(str::to_owned)
    } else {
        None
    };
    let cached_token = if allow_token_only && auth_token.is_none() {
        cached_token_for(&username, token_store)
    } else {
        None
    };
    let mut password = env_password
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_owned();
    let needs_password_prompt = if allow_token_only {
        password.is_empty() && auth_token.is_none() && cached_token.is_none()
    } else {
        password.is_empty()
    };
    if needs_password_prompt
        && is_tty
        && let Some(entered) = password_prompt("校园网密码：")
    {
        password = entered;
    }
    Credentials {
        username,
        password,
        auth_token,
        cached_token,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use swu_core::service::MemoryTokenStore;

    #[test]
    fn json_mode_writes_interactive_username_prompt_to_stderr_only() {
        let mut reader = Cursor::new(b" 20260001 \n");
        let mut out = Vec::new();
        let mut err = Vec::new();
        let user = read_username_with(None, true, true, &mut reader, &mut out, &mut err);
        assert_eq!(user, "20260001");
        assert!(out.is_empty());
        assert_eq!(String::from_utf8(err).unwrap(), "校园网账号：");

        let mut reader = Cursor::new(b"20260002\n");
        let mut out = Vec::new();
        let mut err = Vec::new();
        let user = read_username_with(None, true, false, &mut reader, &mut out, &mut err);
        assert_eq!(user, "20260002");
        assert_eq!(String::from_utf8(out).unwrap(), "校园网账号：");
        assert!(err.is_empty());
    }

    #[test]
    fn non_tty_never_prompts_for_username_or_password() {
        let mut reader = Cursor::new(b"ignored\n");
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut prompted = false;
        let mut prompt = |_: &str| {
            prompted = true;
            Some("never".into())
        };
        let creds = read_credentials_with(
            None,
            None,
            None,
            false,
            true,
            true,
            None,
            &mut reader,
            &mut out,
            &mut err,
            &mut prompt,
        );
        assert!(!prompted);
        assert!(out.is_empty());
        assert!(err.is_empty());
        assert_eq!(creds.username, "");
        assert_eq!(creds.password, "");
        assert_eq!(creds.auth_token, None);
    }

    #[test]
    fn setup_ignores_auth_token_and_token_cache_and_prompts_missing_password() {
        let store = MemoryTokenStore::default();
        store.save("student", "cached-token", "student").unwrap();
        let mut reader = Cursor::new(b"");
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut prompts = Vec::new();
        let mut prompt = |label: &str| {
            prompts.push(label.to_owned());
            Some("entered-pass".into())
        };
        let creds = read_credentials_with(
            Some("student"),
            None,
            Some("env-token"),
            true,
            false,
            false,
            Some(&store),
            &mut reader,
            &mut out,
            &mut err,
            &mut prompt,
        );
        assert_eq!(creds.username, "student");
        assert_eq!(creds.password, "entered-pass");
        assert_eq!(creds.auth_token, None);
        assert_eq!(creds.cached_token, None);
        assert_eq!(prompts, vec!["校园网密码："]);
    }

    #[test]
    fn cached_or_supplied_token_skips_password_prompt_when_allowed() {
        let store = MemoryTokenStore::default();
        store.save("student", "cached-token", "student").unwrap();
        for (env_token, store_opt, expected_cache) in [
            (Some("   "), None, None),
            (None, Some(&store as &dyn TokenStore), Some("cached-token")),
        ] {
            let mut reader = Cursor::new(b"");
            let mut out = Vec::new();
            let mut err = Vec::new();
            let mut prompt = |_: &str| -> Option<String> {
                panic!("password prompt must not run when token or cache exists")
            };
            let creds = read_credentials_with(
                Some("student"),
                None,
                env_token,
                true,
                true,
                true,
                store_opt,
                &mut reader,
                &mut out,
                &mut err,
                &mut prompt,
            );
            assert_eq!(creds.auth_token.as_deref(), env_token);
            assert_eq!(creds.cached_token.as_deref(), expected_cache);
            assert!(creds.password.is_empty());
        }
    }
}
