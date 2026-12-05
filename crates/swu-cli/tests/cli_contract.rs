use std::process::{Command, Output, Stdio};

fn cli(args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_swu-checkin"));
    cmd.args(args).stdin(Stdio::null());
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("SWU") {
            cmd.env_remove(key);
        }
    }
    cmd.env("SWU_OCR_DIR", "/nonexistent/unused-ocr");
    cmd
}
fn exact(out: Output, code: i32, stdout: &str, stderr: &str) {
    assert_eq!(out.status.code(), Some(code));
    assert_eq!(String::from_utf8(out.stdout).unwrap(), stdout);
    assert_eq!(String::from_utf8(out.stderr).unwrap(), stderr);
}

#[test]
fn version_and_legacy_flag_safety() {
    exact(
        cli(&["--version"]).output().unwrap(),
        0,
        concat!("swu-checkin ", env!("CARGO_PKG_VERSION"), "\n"),
        "",
    );
    let legacy =
        "setup、doctor、status、import-token 和 clear-token 不支持旧式 --json/--probe 选项\n";
    for command in ["setup", "doctor", "status", "import-token", "clear-token"] {
        for flag in ["--probe", "--json"] {
            for args in [[command, flag], [flag, command]] {
                exact(cli(&args).output().unwrap(), 2, "", legacy);
            }
        }
    }
    for args in [["run", "--probe"], ["--probe", "run"]] {
        exact(
            cli(&args).output().unwrap(),
            2,
            "",
            "run 不能与旧式 --probe 同时使用\n",
        );
    }
    exact(
        cli(&["run", "--json"])
            .env("SWUDK_PROBE_ONLY", "1")
            .env("SWUDK_LOCK_FILE", "relative")
            .output()
            .unwrap(),
        2,
        "",
        "安全开关 SWUDK_PROBE_ONLY=1 已启用，拒绝执行正式签到。\n",
    );
}

#[test]
fn admin_rejects_noninteractive_or_unprivileged_use() {
    let result = cli(&["admin", "set-credentials"]).output().unwrap();
    assert_eq!(result.status.code(), Some(2));
    assert!(result.stdout.is_empty());
    let error = String::from_utf8(result.stderr).unwrap();
    if cfg!(target_os = "linux") {
        assert!(matches!(
            error.trim_end(),
            "请使用 sudo 运行此命令。" | "请在交互终端输入凭据。"
        ));
    } else {
        assert_eq!(error.trim_end(), "此管理命令仅支持 Linux。");
    }
}

#[test]
fn readonly_commands_handle_missing_sessions_without_lock_or_status_writes() {
    let dir = tempfile::tempdir().unwrap();
    let lock = dir.path().join("checkin.lock");
    let status = dir.path().join("status.json");
    for args in [&["probe", "--json"][..], &["--json", "probe"], &["--json"]] {
        let out = cli(args)
            .env("SWUDK_USERNAME", "synthetic")
            .env("SWUDK_PROBE_ONLY", "1")
            .env("SWUDK_STATUS_FILE", &status)
            .env("SWUDK_LOCK_FILE", &lock)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        let result = swu_core::models::CheckinResult::from_json_str(
            std::str::from_utf8(&out.stdout).unwrap(),
        )
        .unwrap();
        assert_eq!(result.mode, swu_core::models::RunMode::Probe);
        assert!(!lock.exists());
        assert!(!status.exists());
    }
    let doctor = cli(&["doctor"])
        .env("SWUDK_USERNAME", "synthetic")
        .env("SWUDK_STATUS_FILE", &status)
        .output()
        .unwrap();
    assert_eq!(doctor.status.code(), Some(1));
    assert!(
        String::from_utf8(doctor.stdout)
            .unwrap()
            .contains("SWU Authentication")
    );
    let setup = cli(&["setup"])
        .env("SWUDK_USERNAME", "synthetic")
        .env("SWUDK_STATUS_FILE", &status)
        .output()
        .unwrap();
    assert_eq!(setup.status.code(), Some(1));
    assert!(
        String::from_utf8(setup.stdout)
            .unwrap()
            .contains("配置验证失败")
    );
    exact(
        cli(&["import-token", "--stdin"]).output().unwrap(),
        1,
        "",
        "认证令牌导入失败：使用 --stdin 时请先设置 SWUDK_USERNAME\n",
    );
    exact(
        cli(&["clear-token"])
            .env("SWUDK_USERNAME", "synthetic")
            .env("SWUDK_STATUS_FILE", &status)
            .output()
            .unwrap(),
        0,
        "已清除本地认证令牌缓存。\n",
        "",
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn import_rejects_invalid_stdin_and_clear_is_account_scoped() {
    use std::io::Write;
    use swu_core::service::TokenStore;
    use swu_platform::token_store::FileTokenStore;

    let dir = tempfile::tempdir().unwrap();
    let status = dir.path().join("status.json");
    let file = dir.path().join("auth-token-cache");
    let store = FileTokenStore::new(&file);
    store.save("fixture", "synthetic-token", "fixture").unwrap();
    let before = std::fs::read(&file).unwrap();
    let mut child = cli(&["import-token", "--stdin"])
        .env("SWUDK_USERNAME", "fixture")
        .env("SWUDK_STATUS_FILE", &status)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"invalid synthetic sentinel\r\n")
        .unwrap();
    exact(
        child.wait_with_output().unwrap(),
        1,
        "",
        "认证令牌校验失败，未写入缓存。\n",
    );
    assert_eq!(std::fs::read(&file).unwrap(), before);
    for user in ["other", "fixture"] {
        exact(
            cli(&["clear-token"])
                .env("SWUDK_USERNAME", user)
                .env("SWUDK_STATUS_FILE", &status)
                .output()
                .unwrap(),
            0,
            "已清除本地认证令牌缓存。\n",
            "",
        );
        assert_eq!(file.exists(), user == "other");
    }
}

#[test]
fn lock_busy_and_bad_lock_have_empty_stdout() {
    let dir = tempfile::tempdir().unwrap();
    let lock = dir.path().join("formal.lock");
    let _held = swu_platform::lock::RuntimeLock::acquire(&lock)
        .unwrap()
        .unwrap();
    for args in [&["--json"][..], &["run", "--json"]] {
        exact(
            cli(args).env("SWUDK_LOCK_FILE", &lock).output().unwrap(),
            0,
            "",
            "已有签到任务正在运行，本次跳过。\n",
        );
        exact(
            cli(args)
                .env("SWUDK_LOCK_FILE", "relative")
                .output()
                .unwrap(),
            1,
            "",
            "无法安全获取签到运行锁，本次未执行。\n",
        );
    }
}

#[test]
fn help_and_status_work_with_missing_ocr_files() {
    let out = cli(&["--help"]).output().unwrap();
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("actions-result")
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("status.json");
    exact(
        cli(&["status", "--file", ""])
            .env("SWUDK_STATUS_FILE", &path)
            .output()
            .unwrap(),
        0,
        &format!("尚无本地运行状态：{}\n", path.display()),
        "",
    );
    exact(
        cli(&["status", "--file"]).arg(&path).output().unwrap(),
        0,
        &format!("尚无本地运行状态：{}\n", path.display()),
        "",
    );
    std::fs::write(&path, b"{").unwrap();
    exact(
        cli(&["status", "--file"]).arg(&path).output().unwrap(),
        1,
        "",
        "无法读取本地状态文件\n",
    );
    std::fs::write(&path, b"{}").unwrap();
    exact(
        cli(&["status", "--file"]).arg(&path).output().unwrap(),
        1,
        "",
        "本地状态文件结构无效\n",
    );
}

#[test]
fn actions_result_writes_valid_output_once_and_preserves_it_on_error() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("result.json");
    let output = dir.path().join("github-output");
    let document = r#"{"schema_version":1,"mode":"checkin","status":"success","code":1,"message":"签到成功","attempts":1,"duration_ms":0}"#;
    std::fs::write(&input, document).unwrap();
    exact(
        cli(&["actions-result"])
            .arg(&input)
            .arg(&output)
            .output()
            .unwrap(),
        0,
        "",
        "",
    );
    let contents = std::fs::read_to_string(&output).unwrap();
    assert_eq!(
        contents.replace("\r\n", "\n"),
        format!(
            "status_code=1\nstatus_msg=签到成功\nstatus_name=success\nfull_result={document}\n"
        )
    );
    for invalid in [
        document.replace("checkin", "probe"),
        document.replace("\"code\":1", "\"code\":true"),
        "{}".into(),
    ] {
        std::fs::write(&input, invalid).unwrap();
        exact(
            cli(&["actions-result"])
                .arg(&input)
                .arg(&output)
                .output()
                .unwrap(),
            2,
            "",
            "结构化签到结果无效：ValueError\n",
        );
        assert_eq!(std::fs::read_to_string(&output).unwrap(), contents);
    }
}

#[test]
fn notify_dispatches_configuration_errors_before_any_delivery() {
    let mut cmd = cli(&["notify"]);
    cmd.env("SWUDK_NOTIFY_CHANNEL", "unsupported");
    exact(
        cmd.output().unwrap(),
        2,
        "",
        "notify stage=config reason=invalid_channel outcome=not_sent\n",
    );
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let mut alias = cli(&[]);
        alias
            .arg0("/fixture/swu-checkin-notify")
            .env("SWUDK_NOTIFY_CHANNEL", "unsupported");
        exact(
            alias.output().unwrap(),
            2,
            "",
            "notify stage=config reason=invalid_channel outcome=not_sent\n",
        );
    }
    #[cfg(windows)]
    {
        let dir = tempfile::tempdir().unwrap();
        let alias = dir.path().join("SwU-ChEcKiN-NoTiFy.ExE");
        std::fs::copy(env!("CARGO_BIN_EXE_swu-checkin"), &alias).unwrap();
        exact(
            Command::new(alias)
                .env("SWUDK_NOTIFY_CHANNEL", "unsupported")
                .output()
                .unwrap(),
            2,
            "",
            "notify stage=config reason=invalid_channel outcome=not_sent\n",
        );
    }
}

#[test]
fn contract_handshake_is_feature_gated() {
    let output = cli(&["--contract-offline-version"]).output().unwrap();
    #[cfg(feature = "contract-offline")]
    exact(output, 0, "swu-contract-v1\n", "");
    #[cfg(not(feature = "contract-offline"))]
    exact(output, 2, "", "参数无效，请使用 --help 查看用法。\n");
}

#[test]
fn formal_run_outputs_single_line_json_redirects_diagnostics_and_records_status() {
    let dir = tempfile::tempdir().unwrap();
    let lock = dir.path().join("formal.lock");
    let status = dir.path().join("status.json");

    // Without password or token, formal run fails closed without hitting network and writes status.
    for args in [&["run", "--json"][..], &["--json"]] {
        let out = cli(args)
            .env("SWUDK_USERNAME", "synthetic")
            .env("SWUDK_LOCK_FILE", &lock)
            .env("SWUDK_STATUS_FILE", &status)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        let stdout = String::from_utf8(out.stdout).unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(stdout.lines().count(), 1);
        assert!(!stderr.contains("尚未启用"));
        assert!(stderr.contains("stage=token_validation"));
        let result = swu_core::models::CheckinResult::from_json_str(stdout.trim()).unwrap();
        assert_eq!(result.mode, swu_core::models::RunMode::Checkin);
        assert_eq!(result.code, 4);
        assert_eq!(result.attempts, 1);
    }

    // With password and no OCR provider compiled in, formal run fails safely at auth (code 3)
    // and never leaks the password to stdout, stderr, or status.json.
    let secret = "super-secret-password-value";
    let text_run = cli(&["run"])
        .env("SWUDK_USERNAME", "synthetic")
        .env("SWUDK_PASSWORD", secret)
        .env("SWUDK_LOCK_FILE", &lock)
        .env("SWUDK_STATUS_FILE", &status)
        .env("SWUDK_MAX_ATTEMPTS", "0")
        .env("SWUDK_RETRY_DELAY", "invalid")
        .output()
        .unwrap();
    assert_eq!(text_run.status.code(), Some(1));
    let stdout = String::from_utf8(text_run.stdout).unwrap();
    let stderr = String::from_utf8(text_run.stderr).unwrap();
    assert!(stdout.contains("[3] 登录失败"));
    assert!(!stdout.contains(secret));
    assert!(!stderr.contains(secret));
    assert!(stderr.is_empty());

    let stored = swu_platform::storage::load_run_status(&status)
        .unwrap()
        .unwrap();
    assert!(!stored.successful);
    assert_eq!(stored.attempts.len(), 3);
    assert_eq!(stored.attempts.last().unwrap().code, 3);
    let status_text = std::fs::read_to_string(&status).unwrap();
    assert!(!status_text.contains(secret));

    let status_cmd = cli(&["status", "--file"]).arg(&status).output().unwrap();
    assert_eq!(status_cmd.status.code(), Some(0));
    let status_stdout = String::from_utf8(status_cmd.stdout).unwrap();
    assert!(status_stdout.contains("[3] 登录失败"));
}

#[test]
fn formal_run_ignores_status_save_errors_and_rejects_whitespace_token() {
    let dir = tempfile::tempdir().unwrap();
    let lock = dir.path().join("formal.lock");
    let bad_status_path = dir.path().join("status-dir");
    std::fs::create_dir(&bad_status_path).unwrap();

    let out = cli(&["run", "--json"])
        .env("SWUDK_USERNAME", "synthetic")
        .env("SWUDK_AUTH_TOKEN", "   ")
        .env("SWUDK_LOCK_FILE", &lock)
        .env("SWUDK_STATUS_FILE", &bad_status_path)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(stdout.lines().count(), 1);
    let result = swu_core::models::CheckinResult::from_json_str(stdout.trim()).unwrap();
    assert_eq!(result.mode, swu_core::models::RunMode::Checkin);
    assert_eq!(result.code, 4);
    assert!(stderr.contains("状态记录失败：StatusStorageError"));
    assert!(!stderr.contains("status-dir"));
}

#[test]
fn setup_requires_password_and_ignores_auth_token_env() {
    let dir = tempfile::tempdir().unwrap();
    let lock = dir.path().join("formal.lock");
    let status = dir.path().join("status.json");
    let out = cli(&["setup"])
        .env("SWUDK_USERNAME", "synthetic")
        .env("SWUDK_AUTH_TOKEN", "synthetic-token")
        .env("SWUDK_LOCK_FILE", &lock)
        .env("SWUDK_STATUS_FILE", &status)
        .output()
        .unwrap();
    exact(out, 1, "配置验证失败：账号和密码不能为空\n", "");
    assert!(!lock.exists());
    assert!(!status.exists());
}

#[test]
fn qr_login_and_import_cookie_help_and_flag_validation() {
    let qr_help = cli(&["qr-login", "--help"]).output().unwrap();
    assert_eq!(qr_help.status.code(), Some(0));
    assert!(qr_help.stderr.is_empty());
    let qr_help_text = String::from_utf8(qr_help.stdout).unwrap();
    assert!(qr_help_text.contains("--timeout"));
    assert!(qr_help_text.contains("--invert"));
    assert!(!qr_help_text.contains("--cookie"));
    assert!(!qr_help_text.contains("--token"));

    let cookie_help = cli(&["import-cookie", "--help"]).output().unwrap();
    assert_eq!(cookie_help.status.code(), Some(0));
    assert!(cookie_help.stderr.is_empty());
    let cookie_help_text = String::from_utf8(cookie_help.stdout).unwrap();
    assert!(cookie_help_text.contains("--stdin"));
    assert!(!cookie_help_text.contains("--cookie"));
    assert!(!cookie_help_text.contains("--token"));

    for command in ["qr-login", "import-cookie"] {
        for flag in ["--probe", "--json"] {
            for args in [[command, flag], [flag, command]] {
                exact(
                    cli(&args).output().unwrap(),
                    2,
                    "",
                    "此子命令不支持旧式 --json/--probe 选项\n",
                );
            }
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let lock = dir.path().join("checkin.lock");
    let status = dir.path().join("status.json");
    let rejected_flag = cli(&["import-cookie", "--cookie", "foo"])
        .env("SWUDK_LOCK_FILE", &lock)
        .env("SWUDK_STATUS_FILE", &status)
        .output()
        .unwrap();
    exact(rejected_flag, 2, "", "参数无效，请使用 --help 查看用法。\n");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn qr_login_fails_closed_on_invalid_timeout_or_missing_username_without_writes() {
    let dir = tempfile::tempdir().unwrap();
    let lock = dir.path().join("checkin.lock");
    let status = dir.path().join("status.json");

    for timeout in ["0", "121"] {
        let out = cli(&["qr-login", "--timeout", timeout])
            .env("SWUDK_USERNAME", "synthetic")
            .env("SWUDK_LOCK_FILE", &lock)
            .env("SWUDK_STATUS_FILE", &status)
            .output()
            .unwrap();
        exact(out, 2, "", "二维码超时时间须在 1 到 120 秒之间。\n");
    }

    let missing_user = cli(&["qr-login"])
        .env("SWUDK_LOCK_FILE", &lock)
        .env("SWUDK_STATUS_FILE", &status)
        .output()
        .unwrap();
    exact(missing_user, 1, "", "钉钉扫码登录失败：账号不能为空\n");

    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn import_cookie_stdin_rejects_missing_user_empty_and_invalid_payloads_offline() {
    use std::io::Write;
    use swu_core::service::TokenStore;
    use swu_platform::token_store::FileTokenStore;

    let dir = tempfile::tempdir().unwrap();
    let lock = dir.path().join("checkin.lock");
    let status = dir.path().join("status.json");
    let cache = dir.path().join("auth-token-cache");

    exact(
        cli(&["import-cookie", "--stdin"])
            .env("SWUDK_LOCK_FILE", &lock)
            .env("SWUDK_STATUS_FILE", &status)
            .output()
            .unwrap(),
        1,
        "",
        "浏览器 Cookie 导入失败：使用 --stdin 时请先设置 SWUDK_USERNAME\n",
    );

    exact(
        cli(&["import-cookie", "--stdin"])
            .env("SWUDK_USERNAME", "fixture")
            .env("SWUDK_LOCK_FILE", &lock)
            .env("SWUDK_STATUS_FILE", &status)
            .output()
            .unwrap(),
        1,
        "",
        "浏览器 Cookie 导入失败：Cookie 不能为空\n",
    );

    exact(
        cli(&["import-cookie"])
            .env("SWUDK_USERNAME", "fixture")
            .env("SWUDK_LOCK_FILE", &lock)
            .env("SWUDK_STATUS_FILE", &status)
            .output()
            .unwrap(),
        1,
        "",
        "浏览器 Cookie 导入失败：Cookie 不能为空\n",
    );

    let oversized_boundary = format!("TGC={}\n", "Z".repeat(4093));
    let oversized_large = format!("TGC={}\n", "W".repeat(5000));
    let cases = [
        ("malformed-no-equals-secret123\r\n", "secret123"),
        ("TGC=bad space secret456\n", "secret456"),
        ("_ga=secret_ga_789; theme=dark\n", "secret_ga_789"),
        (oversized_boundary.as_str(), "ZZZZZZZZ"),
        (oversized_large.as_str(), "WWWWWWWW"),
        ("TGC=secret-line-1\nCASTGC=secret-line-2\n", "secret-line-1"),
        ("\nTGC=secret-after-newline\n", "secret-after-newline"),
    ];
    for (payload, secret_marker) in cases {
        let mut child = cli(&["import-cookie", "--stdin"])
            .env("SWUDK_USERNAME", "fixture")
            .env("SWUDK_LOCK_FILE", &lock)
            .env("SWUDK_STATUS_FILE", &status)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let stdout = String::from_utf8(out.stdout.clone()).unwrap();
        let stderr = String::from_utf8(out.stderr.clone()).unwrap();
        assert!(!stdout.contains(secret_marker));
        assert!(!stderr.contains(secret_marker));
        exact(out, 1, "", "浏览器 Cookie 校验失败，未写入缓存。\n");
        assert!(!lock.exists());
        assert!(!status.exists());
        assert!(!cache.exists());
    }

    // Existing token cache remains untouched on rejected cookie import.
    let store = FileTokenStore::new(&cache);
    store.save("fixture", "synthetic-token", "fixture").unwrap();
    let before = std::fs::read(&cache).unwrap();
    let mut child = cli(&["import-cookie", "--stdin"])
        .env("SWUDK_USERNAME", "fixture")
        .env("SWUDK_LOCK_FILE", &lock)
        .env("SWUDK_STATUS_FILE", &status)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"TGC=line1\nCASTGC=line2\n")
        .unwrap();
    exact(
        child.wait_with_output().unwrap(),
        1,
        "",
        "浏览器 Cookie 校验失败，未写入缓存。\n",
    );
    assert_eq!(std::fs::read(&cache).unwrap(), before);
}
