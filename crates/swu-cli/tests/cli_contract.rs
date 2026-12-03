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
