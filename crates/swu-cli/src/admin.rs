//! Explicit local administration for the opt-in Rust deployment.
#[cfg(not(target_os = "linux"))]
pub(crate) fn set_credentials(_: bool) -> i32 {
    eprintln!("此管理命令仅支持 Linux。");
    2
}

#[cfg(target_os = "linux")]
pub(crate) fn set_credentials(sync_notify: bool) -> i32 {
    // SAFETY: geteuid only reads the effective user ID.
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("请使用 sudo 运行此命令。");
        return 2;
    }
    match linux::run(sync_notify) {
        Ok(message) => {
            println!("{message}");
            0
        }
        Err((code, message)) => {
            eprintln!("{message}");
            code
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        fs::{self, OpenOptions},
        io::{self, BufRead, IsTerminal, Read, Write},
        os::unix::fs::{MetadataExt, OpenOptionsExt},
        path::Path,
        process::{Command, Stdio},
    };

    type Failure = (i32, &'static str);
    const INVALID: Failure = (2, "凭据输入无效，未保存。");
    const SAVE_ERROR: Failure = (1, "凭据保存失败。");
    const CONFIG_DIR: &str = "/etc/swu-checkin";
    const TIMER: &str = "swu-checkin-rust-notify.timer";

    pub(super) fn run(sync_notify: bool) -> Result<&'static str, Failure> {
        let dir = Path::new(CONFIG_DIR);
        // Do not follow a substituted root configuration directory before writing
        // credentials or deciding whether to activate a timer.
        match fs::symlink_metadata(dir) {
            Ok(m) if m.is_dir() && m.uid() == 0 && m.mode() & 0o022 == 0 => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            _ => return Err((1, "配置目录不安全或无法访问。")),
        }
        if sync_notify {
            let enabled = sync(&dir.join("notify.env"), 0, |args| {
                Command::new("/usr/bin/systemctl")
                    .args(args)
                    .env_clear()
                    .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success())
            })?;
            return Ok(if enabled {
                "独立 Rust 通知定时器已启用。"
            } else {
                "独立 Rust 通知定时器已禁用。"
            });
        }
        if !io::stdin().is_terminal() {
            return Err((2, "请在交互终端输入凭据。"));
        }
        eprint!("西南大学统一身份认证账号：");
        io::stderr().flush().map_err(|_| INVALID)?;
        let mut username = String::new();
        let n = io::stdin()
            .lock()
            .take(65_537)
            .read_line(&mut username)
            .map_err(|_| INVALID)?;
        if n == 0 || n > 65_536 || username.trim().is_empty() {
            return Err(INVALID);
        }
        let password = rpassword::prompt_password("西南大学统一身份认证密码（输入不显示）：")
            .map_err(|_| INVALID)?;
        let confirm = rpassword::prompt_password("再次输入密码：").map_err(|_| INVALID)?;
        save(
            &dir.join("credentials.env"),
            username.trim(),
            &password,
            &confirm,
        )?;
        Ok("凭据已安全保存。")
    }

    pub(super) fn save(
        path: &Path,
        username: &str,
        password: &str,
        confirm: &str,
    ) -> Result<(), Failure> {
        if username.trim().is_empty()
            || password.is_empty()
            || username.contains(['\r', '\n', '\0'])
            || password.contains(['\r', '\n', '\0'])
        {
            return Err(INVALID);
        }
        if password != confirm {
            return Err((2, "两次密码不一致，未保存。"));
        }
        swu_platform::linux_creds::write_linux_credentials_env(path, username, password)
            .map_err(|_| SAVE_ERROR)
    }

    // Accept one shell-quoted word, without evaluating expansions or comments.
    // This follows shlex.split(comments=False) used by the existing admin tool.
    fn word(raw: &str) -> Option<String> {
        let mut chars = raw.trim().chars();
        let mut out = String::new();
        let mut quote = None;
        while let Some(c) = chars.next() {
            match (quote, c) {
                (Some(q), c) if c == q => quote = None,
                (None, '\'' | '"') => quote = Some(c),
                (None, '\\') => out.push(chars.next()?),
                (Some('"'), '\\') => {
                    let escaped = chars.next()?;
                    if !matches!(escaped, '"' | '\\') {
                        out.push('\\');
                    }
                    out.push(escaped);
                }
                (None, ' ' | '\t' | '\r' | '\n') => return None,
                _ => out.push(c),
            }
        }
        quote.is_none().then_some(out)
    }

    fn valid_notify(text: &str) -> bool {
        if text.contains('\0') {
            return false;
        }
        let (mut target, mut channel, mut token) =
            (String::new(), "telegram".to_owned(), String::new());
        for line in text
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with('#'))
        {
            let Some((key, raw)) = line.split_once('=') else {
                return false;
            };
            let key = key.trim();
            let mut name = key.bytes();
            if !name
                .next()
                .is_some_and(|c| c == b'_' || c.is_ascii_alphabetic())
                || !name.all(|c| c == b'_' || c.is_ascii_alphanumeric())
            {
                return false;
            }
            let Some(v) = word(raw) else {
                return false;
            };
            match key {
                "SWUDK_NOTIFY_TARGET" => target = v,
                "SWUDK_NOTIFY_CHANNEL" => channel = v,
                "SWUDK_TELEGRAM_BOT_TOKEN" => token = v,
                _ => {}
            }
        }
        if target.trim().is_empty() {
            return false;
        }
        match channel.as_str() {
            "email" => true,
            "telegram" => token.split_once(':').is_some_and(|(a, b)| {
                !a.is_empty()
                    && a.bytes().all(|c| c.is_ascii_digit())
                    && !b.is_empty()
                    && b.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
            }),
            _ => false,
        }
    }

    fn configured(path: &Path, uid: u32) -> Option<bool> {
        let mut text = String::new();
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .ok()?;
        let m = file.metadata().ok()?;
        const MAX: u64 = 65_536;
        if !m.is_file() || m.uid() != uid || m.mode() & 0o077 != 0 || m.len() > MAX {
            return None;
        }
        file.take(MAX + 1).read_to_string(&mut text).ok()?;
        Some(text.len() as u64 <= MAX && valid_notify(&text))
    }

    pub(super) fn sync(
        path: &Path,
        owner: u32,
        systemctl: impl FnOnce([&str; 3]) -> bool,
    ) -> Result<bool, Failure> {
        let enabled = configured(path, owner).unwrap_or(false);
        if !systemctl([if enabled { "enable" } else { "disable" }, "--now", TIMER]) {
            return Err((1, "独立 Rust 通知定时器同步失败。"));
        }
        Ok(enabled)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::linux::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn invalid_credentials_preserve_existing_file_and_error_is_fixed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("credentials.env");
        fs::write(&file, b"existing").unwrap();
        for (user, pass, confirm) in [
            ("", "fixture", "fixture"),
            ("user", "", ""),
            ("user", "fixture", "different"),
            ("user", "bad\nvalue", "bad\nvalue"),
        ] {
            assert!(save(&file, user, pass, confirm).is_err());
            assert_eq!(fs::read(&file).unwrap(), b"existing");
        }
        save(&file, " user ", "test-value", "test-value").unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "SWUDK_USERNAME=\"user\"\nSWUDK_PASSWORD=\"test-value\"\n"
        );
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn sync_only_touches_candidate_notification_timer() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("notify.env");
        for (content, expected) in [
            (None, false),
            (Some("SWUDK_NOTIFY_TARGET=x\n"), false),
            (
                Some("SWUDK_NOTIFY_TARGET=x\nSWUDK_TELEGRAM_BOT_TOKEN=123:test\n"),
                true,
            ),
            (
                Some("SWUDK_NOTIFY_TARGET=x\nSWUDK_NOTIFY_CHANNEL=email\n"),
                true,
            ),
            (
                Some("SWUDK_NOTIFY_TARGET=' '\nSWUDK_NOTIFY_CHANNEL=email\n"),
                false,
            ),
            (
                Some("SWUDK_NOTIFY_TARGET=x # inline\nSWUDK_NOTIFY_CHANNEL=email\n"),
                false,
            ),
            (Some("SWUDK_NOTIFY_TARGET='broken\n"), false),
        ] {
            if let Some(text) = content {
                fs::write(&config, text).unwrap();
                fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
            }
            let uid = std::os::unix::fs::MetadataExt::uid(&fs::metadata(dir.path()).unwrap());
            let state = sync(&config, uid, |args| {
                assert_eq!(
                    args,
                    [
                        if expected { "enable" } else { "disable" },
                        "--now",
                        "swu-checkin-rust-notify.timer"
                    ]
                );
                true
            })
            .unwrap();
            assert_eq!(state, expected);
        }
        assert!(!dir.path().join("credentials.env").exists());
    }

    #[test]
    fn sync_disables_on_unsafe_files_and_reports_systemctl_failure() {
        use std::os::unix::fs::{MetadataExt, symlink};
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("notify.env");
        let link = root.path().join("link");
        fs::write(&file, "SWUDK_NOTIFY_TARGET=x\nSWUDK_NOTIFY_CHANNEL=email\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        let uid = fs::metadata(&file).unwrap().uid();
        let disabled = |args: [&str; 3]| {
            assert_eq!(args, ["disable", "--now", "swu-checkin-rust-notify.timer"]);
            true
        };
        assert!(!sync(&file, uid, disabled).unwrap());
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&file, &link).unwrap();
        assert!(!sync(&link, uid, disabled).unwrap());
        assert!(!sync(&file, uid.wrapping_add(1), disabled).unwrap());
        assert_eq!(sync(&file, uid, |_| false).unwrap_err().0, 1);
    }
}
