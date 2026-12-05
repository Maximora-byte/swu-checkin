//! Read-only checks use an existing user-authorized session or explicit credentials.
//! The authenticated profile must match the requested student before any subsequent reads.

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use std::{env, sync::Arc};

use swu_core::api_models::StudentProfile;
use swu_core::qr_login::{
    MAX_QR_LIFETIME_SECS, QrLoginConfig, QrLoginError, QrLoginEvent, authenticate_dingtalk_qr,
};
use swu_core::qr_render::encode_qr_matrix;
use swu_core::service::{CheckinService, DoctorReport, ImportTokenError, TokenStore};
use swu_core::status::CheckinStatus;
use swu_platform::token_store::FileTokenStore;

use crate::commands_online;
use crate::interactive;

#[derive(Clone, Copy)]
pub(crate) enum ReadOperation {
    Probe { json: bool },
    Setup,
    Doctor,
}

pub(crate) fn inspect(operation: ReadOperation) -> i32 {
    match operation {
        ReadOperation::Probe { json } => {
            let creds = interactive::read_credentials(json, true);
            let token_store = FileTokenStore::default_location()
                .ok()
                .map(|store| Arc::new(store) as Arc<dyn TokenStore>);
            let service = commands_online::build_online_service(
                json,
                commands_online::default_captcha_provider(),
                commands_online::default_history_path(),
                token_store,
                creds.auth_token,
                false,
            );
            let result = service.run_probe(&creds.username, &creds.password);
            if json {
                println!("{}", result.to_json_compact());
            } else {
                println!("[{}] {}", result.code, result.message);
            }
            i32::from(
                !CheckinStatus::from_code(result.code)
                    .is_some_and(CheckinStatus::is_successful_probe),
            )
        }
        ReadOperation::Doctor => {
            let creds = interactive::read_credentials(false, true);
            let credentials = !creds.username.is_empty()
                && (!creds.password.is_empty()
                    || creds.auth_token.is_some()
                    || creds.cached_token.is_some());
            if !credentials {
                let report = DoctorReport {
                    authentication: false,
                    leave_policy: false,
                    student_profile: false,
                    dormitory_schema: false,
                    checkin_api: false,
                };
                return print_diagnostics(&report, false, false);
            }
            let effective_token = creds.auth_token.or_else(|| {
                creds
                    .password
                    .is_empty()
                    .then_some(creds.cached_token)
                    .flatten()
            });
            let service = commands_online::build_online_service(
                false,
                commands_online::default_captcha_provider(),
                commands_online::default_history_path(),
                None,
                effective_token,
                false,
            );
            let report = service.diagnose(&creds.username, &creds.password, false, false);
            print_diagnostics(&report, true, false)
        }
        ReadOperation::Setup => {
            let creds = interactive::read_credentials(false, false);
            if creds.username.is_empty() || creds.password.is_empty() {
                println!("配置验证失败：账号和密码不能为空");
                return 1;
            }
            let service = commands_online::build_online_service(
                false,
                commands_online::default_captcha_provider(),
                commands_online::default_history_path(),
                None,
                None,
                false,
            );
            let report = service.diagnose(&creds.username, &creds.password, false, false);
            print_diagnostics(&report, true, true)
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn inspect_session(
    operation: ReadOperation,
    service: CheckinService,
    user: &str,
    token: Option<String>,
) -> i32 {
    // Keep the service's token cache in memory for reads: a failed validation
    // must not overwrite or delete the cache loaded above.
    let credentials = token.is_some();
    let json_output = matches!(operation, ReadOperation::Probe { json: true });
    let service = service.with_auth_token(token).with_diagnostic(move |msg| {
        if json_output {
            eprintln!("{msg}");
        } else {
            println!("{msg}");
        }
    });
    let ReadOperation::Probe { json } = operation else {
        let report = service.diagnose(user, "", false, false);
        return print_diagnostics(
            &report,
            credentials,
            matches!(operation, ReadOperation::Setup),
        );
    };
    let result = service.run_probe(user, "");
    if json {
        println!("{}", result.to_json_compact());
    } else {
        println!("[{}] {}", result.code, result.message);
    }
    i32::from(
        !CheckinStatus::from_code(result.code).is_some_and(CheckinStatus::is_successful_probe),
    )
}

fn print_diagnostics(report: &DoctorReport, credentials: bool, setup: bool) -> i32 {
    let checks = [
        ("Runtime", true),
        ("Credentials", credentials),
        ("SWU Authentication", report.authentication),
        ("Leave API", report.leave_policy),
        ("Student Profile", report.student_profile),
        ("Dormitory Schema", report.dormitory_schema),
        ("Check-in API", report.checkin_api),
    ];
    let passed = checks.iter().all(|(_, ok)| *ok);
    if setup {
        if passed {
            println!("配置验证成功；本版本不会保存密码或创建明文凭据文件。");
            println!("自动化运行请使用受限权限的环境文件或 Secret，本地运行可继续交互输入。");
        } else {
            println!("配置验证失败；未保存任何凭据。");
        }
    } else {
        for (label, ok) in checks {
            println!("{label:<20} {}", if ok { "✓" } else { "✗" });
        }
    }
    i32::from(!passed)
}

enum StdinSecret {
    Value(String),
    Empty,
    Invalid,
}

fn read_stdin_single_line(
    reader: impl Read,
    max_payload_bytes: usize,
    read_limit: u64,
) -> StdinSecret {
    let mut buf = Vec::new();
    if reader.take(read_limit).read_to_end(&mut buf).is_err() {
        return StdinSecret::Invalid;
    }
    let Ok(text) = std::str::from_utf8(&buf) else {
        return StdinSecret::Invalid;
    };
    let line = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text);
    if line.contains(['\r', '\n']) || line.len() > max_payload_bytes {
        return StdinSecret::Invalid;
    }
    if line.is_empty() {
        StdinSecret::Empty
    } else {
        StdinSecret::Value(line.to_owned())
    }
}

struct ImportSpec {
    missing_stdin_username: &'static str,
    missing_username: &'static str,
    prompt: &'static str,
    empty_secret: &'static str,
    invalid_secret: &'static str,
    saved: &'static str,
    max_stdin_bytes: usize,
    stdin_read_limit: u64,
}

const TOKEN_IMPORT_SPEC: ImportSpec = ImportSpec {
    missing_stdin_username: "认证令牌导入失败：使用 --stdin 时请先设置 SWUDK_USERNAME",
    missing_username: "认证令牌导入失败：账号不能为空",
    prompt: "认证令牌（输入不显示）：",
    empty_secret: "认证令牌导入失败：认证令牌不能为空",
    invalid_secret: "认证令牌校验失败，未写入缓存。",
    saved: "认证令牌已验证并保存至受保护缓存。",
    max_stdin_bytes: 512,
    stdin_read_limit: 515,
};

const COOKIE_IMPORT_SPEC: ImportSpec = ImportSpec {
    missing_stdin_username: "浏览器 Cookie 导入失败：使用 --stdin 时请先设置 SWUDK_USERNAME",
    missing_username: "浏览器 Cookie 导入失败：账号不能为空",
    prompt: "浏览器 Cookie（输入不显示）：",
    empty_secret: "浏览器 Cookie 导入失败：Cookie 不能为空",
    invalid_secret: "浏览器 Cookie 校验失败，未写入缓存。",
    saved: "已通过浏览器 Cookie 验证身份并保存临时令牌至受保护缓存。",
    max_stdin_bytes: 4096,
    stdin_read_limit: 4100,
};

fn default_token_service() -> Option<CheckinService> {
    let Ok(store) = FileTokenStore::default_location() else {
        eprintln!("认证令牌缓存写入失败。");
        return None;
    };
    Some(CheckinService::new().with_token_store(Arc::new(store)))
}

fn save_imported_result(
    result: Result<StudentProfile, ImportTokenError>,
    success_msg: &str,
    auth_error_msg: &str,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    match result {
        Ok(_) => {
            let _ = writeln!(out, "{success_msg}");
            0
        }
        Err(ImportTokenError::Auth(_)) => {
            let _ = writeln!(err, "{auth_error_msg}");
            1
        }
        Err(ImportTokenError::Store(_)) => {
            let _ = writeln!(err, "认证令牌缓存写入失败。");
            1
        }
    }
}

fn run_secret_import(
    from_stdin: bool,
    spec: &ImportSpec,
    import: impl FnOnce(&CheckinService, &str, &str) -> Result<StudentProfile, ImportTokenError>,
) -> i32 {
    let user = if from_stdin {
        env::var("SWUDK_USERNAME")
            .unwrap_or_default()
            .trim()
            .to_owned()
    } else {
        interactive::read_username(false)
    };
    if user.is_empty() {
        let msg = if from_stdin {
            spec.missing_stdin_username
        } else {
            spec.missing_username
        };
        eprintln!("{msg}");
        return 1;
    }
    let secret = if from_stdin {
        match read_stdin_single_line(
            io::stdin().lock(),
            spec.max_stdin_bytes,
            spec.stdin_read_limit,
        ) {
            StdinSecret::Value(v) => v,
            StdinSecret::Empty => {
                eprintln!("{}", spec.empty_secret);
                return 1;
            }
            StdinSecret::Invalid => {
                eprintln!("{}", spec.invalid_secret);
                return 1;
            }
        }
    } else {
        let Some(v) = interactive::prompt_hidden(spec.prompt) else {
            eprintln!("{}", spec.empty_secret);
            return 1;
        };
        v
    };
    let Some(service) = default_token_service() else {
        return 1;
    };
    save_imported_result(
        import(&service, &user, &secret),
        spec.saved,
        spec.invalid_secret,
        &mut io::stdout(),
        &mut io::stderr(),
    )
}

pub(crate) fn import_token(from_stdin: bool) -> i32 {
    run_secret_import(from_stdin, &TOKEN_IMPORT_SPEC, |service, user, token| {
        service.import_auth_token(user, token)
    })
}

pub(crate) fn import_cookie(from_stdin: bool) -> i32 {
    run_secret_import(from_stdin, &COOKIE_IMPORT_SPEC, |service, user, cookie| {
        service.import_from_cas_cookie(user, cookie)
    })
}

fn run_qr_auth(
    timeout_secs: u64,
    invert: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
    authenticate: impl FnOnce(
        QrLoginConfig,
        &AtomicBool,
        &mut dyn FnMut(QrLoginEvent),
    ) -> Result<String, QrLoginError>,
) -> Option<String> {
    let _ = writeln!(
        out,
        "正在向西南大学认证入口申请钉钉二维码（仅作临时应急，约 2 小时有效，不会提交签到）……"
    );
    let _ = out.flush();

    let cancel = AtomicBool::new(false);
    let config = QrLoginConfig {
        timeout: Duration::from_secs(timeout_secs),
        ..QrLoginConfig::default()
    };
    let mut render_error = None;
    let mut on_event = |event| match event {
        QrLoginEvent::QrReady {
            qr_url,
            expires_in_secs,
        } => match encode_qr_matrix(&qr_url) {
            Ok(matrix) => {
                let rendered = matrix.render_terminal_utf8(invert);
                let _ = writeln!(
                    out,
                    "\n请打开手机钉钉扫描下方二维码（有效 {expires_in_secs} 秒；如方块对齐异常请换等宽字体或加 --invert 参数）：\n"
                );
                let _ = writeln!(out, "{rendered}");
                let _ = out.flush();
            }
            Err(render_err) => {
                render_error = Some(render_err);
                cancel.store(true, Ordering::Release);
            }
        },
        QrLoginEvent::ScannedAwaitingConfirm => {
            let _ = writeln!(out, "已扫码，请在手机钉钉点击「确认登录」……");
            let _ = out.flush();
        }
        QrLoginEvent::ExchangingToken => {
            let _ = writeln!(out, "已确认登录，正在校验身份并导入缓存……");
            let _ = out.flush();
        }
    };
    match authenticate(config, &cancel, &mut on_event) {
        Ok(token) => Some(token),
        Err(auth_err) => {
            if let Some(render_err) = render_error {
                let _ = writeln!(err, "钉钉扫码登录失败：{render_err}");
            } else {
                let _ = writeln!(err, "钉钉扫码登录失败：{auth_err}");
            }
            None
        }
    }
}

pub(crate) fn qr_login(timeout_secs: u64, invert: bool) -> i32 {
    if timeout_secs == 0 || timeout_secs > MAX_QR_LIFETIME_SECS {
        eprintln!("二维码超时时间须在 1 到 {MAX_QR_LIFETIME_SECS} 秒之间。");
        return 2;
    }
    let user = interactive::read_username(false);
    if user.is_empty() {
        eprintln!("钉钉扫码登录失败：账号不能为空");
        return 1;
    }
    let mut stdout = io::stdout();
    let mut stderr = io::stderr();
    let Some(token) = run_qr_auth(
        timeout_secs,
        invert,
        &mut stdout,
        &mut stderr,
        |config, cancel, on_event| authenticate_dingtalk_qr(config, cancel, on_event),
    ) else {
        return 1;
    };
    let Some(service) = default_token_service() else {
        return 1;
    };
    validate_and_save(&service, &user, &token)
}

fn validate_and_save(service: &CheckinService, user: &str, token: &str) -> i32 {
    save_imported_result(
        service.import_auth_token(user, token),
        TOKEN_IMPORT_SPEC.saved,
        TOKEN_IMPORT_SPEC.invalid_secret,
        &mut io::stdout(),
        &mut io::stderr(),
    )
}

pub(crate) fn clear_token() -> i32 {
    let user = interactive::read_username(false);
    if user.is_empty() {
        eprintln!("清除本地认证令牌缓存失败：账号不能为空");
        return 1;
    }
    if FileTokenStore::default_location()
        .and_then(|store| store.delete(&user))
        .is_err()
    {
        eprintln!("清除本地认证令牌缓存失败。");
        return 1;
    }
    println!("已清除本地认证令牌缓存。");
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use swu_core::api_models::{DormitoryInfo, JsonId, LeaveRecords, StudentProfile, Transition};
    use swu_core::client::{ClientError, SwuApiClient};

    struct Fixture(Arc<AtomicUsize>);
    impl SwuApiClient for Fixture {
        fn get_student_profile(&self) -> Result<StudentProfile, ClientError> {
            Ok(StudentProfile {
                student_id: "fixture".into(),
            })
        }
        fn get_leave_record_set(&self) -> Result<LeaveRecords, ClientError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(LeaveRecords::default())
        }
        fn get_transition(&self) -> Result<Option<Transition>, ClientError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(None)
        }
        fn get_dormitory_info(&self) -> Result<DormitoryInfo, ClientError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(DormitoryInfo {
                latitude: 0.,
                longitude: 0.,
                building: "fixture".into(),
                room: "fixture".into(),
            })
        }
        fn submit_checkin_form(
            &self,
            _: &JsonId,
            _: &serde_json::Value,
        ) -> Result<serde_json::Value, ClientError> {
            panic!("read-only command attempted a submission")
        }
    }
    fn service(reads: Arc<AtomicUsize>) -> CheckinService {
        CheckinService::new().with_client_factory(move |_, _| Ok(Box::new(Fixture(reads.clone()))))
    }

    #[test]
    fn every_inspection_requires_a_matching_server_identity_before_business_reads() {
        for op in [
            ReadOperation::Setup,
            ReadOperation::Doctor,
            ReadOperation::Probe { json: true },
        ] {
            let reads = Arc::new(AtomicUsize::new(0));
            assert_eq!(
                inspect_session(
                    op,
                    service(reads.clone()),
                    "other",
                    Some("synthetic".into())
                ),
                1
            );
            assert_eq!(reads.load(Ordering::Relaxed), 0);
            assert_eq!(
                inspect_session(
                    op,
                    service(reads.clone()),
                    "fixture",
                    Some("synthetic".into())
                ),
                0
            );
            assert!(reads.load(Ordering::Relaxed) > 0);
        }
    }

    #[test]
    fn only_an_owner_verified_import_reaches_protected_storage() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(FileTokenStore::new(dir.path().join("cache")));
        let service = service(Arc::new(AtomicUsize::new(0))).with_token_store(store.clone());
        assert_eq!(validate_and_save(&service, "other", "synthetic"), 1);
        assert!(!store.path().exists());
        assert_eq!(validate_and_save(&service, "fixture", "synthetic"), 0);
        assert_eq!(store.get("fixture").unwrap().unwrap().student_id, "fixture");
        assert!(store.get("other").unwrap().is_none());
    }

    #[test]
    fn stdin_single_line_reader_enforces_line_and_size_bounds() {
        use std::io::Cursor;

        assert!(matches!(
            read_stdin_single_line(Cursor::new(b""), 4096, 4100),
            StdinSecret::Empty
        ));
        assert!(matches!(
            read_stdin_single_line(Cursor::new(b"\n"), 4096, 4100),
            StdinSecret::Empty
        ));
        assert!(matches!(
            read_stdin_single_line(Cursor::new(b"\r\n"), 4096, 4100),
            StdinSecret::Empty
        ));

        match read_stdin_single_line(Cursor::new(b"TGC=abc123\r\n"), 4096, 4100) {
            StdinSecret::Value(v) => assert_eq!(v, "TGC=abc123"),
            _ => panic!("expected single-line cookie value"),
        }

        let exact = format!("TGC={}\r\n", "a".repeat(4092));
        match read_stdin_single_line(Cursor::new(exact.as_bytes()), 4096, 4100) {
            StdinSecret::Value(v) => assert_eq!(v.len(), 4096),
            _ => panic!("expected exact 4096-byte single-line cookie"),
        }

        let too_long = format!("TGC={}\n", "a".repeat(4093));
        for bad in [
            too_long.as_bytes(),
            b"TGC=a\nCASTGC=b\n".as_slice(),
            b"TGC=a\rCASTGC=b".as_slice(),
            b"\nTGC=a".as_slice(),
            b"TGC=a\n\n".as_slice(),
            &[0xff, 0xfe],
        ] {
            assert!(matches!(
                read_stdin_single_line(Cursor::new(bad), 4096, 4100),
                StdinSecret::Invalid
            ));
        }
    }

    #[test]
    fn qr_auth_renders_qr_without_leaking_url_and_verifies_owner_before_saving() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(FileTokenStore::new(dir.path().join("cache")));
        let service = service(Arc::new(AtomicUsize::new(0))).with_token_store(store.clone());

        for invert in [false, true] {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let qr_url = "https://oapi.dingtalk.com/connect/qrcommit?code=secret-qr-code-xyz";
            let token = run_qr_auth(60, invert, &mut out, &mut err, |cfg, _, emit| {
                assert_eq!(cfg.timeout, Duration::from_secs(60));
                emit(QrLoginEvent::QrReady {
                    qr_url: qr_url.into(),
                    expires_in_secs: 60,
                });
                emit(QrLoginEvent::ScannedAwaitingConfirm);
                emit(QrLoginEvent::ExchangingToken);
                Ok("synthetic-qr-token".into())
            })
            .unwrap();

            let stdout = String::from_utf8(out).unwrap();
            assert!(err.is_empty());
            assert!(!stdout.contains(qr_url));
            assert!(!stdout.contains("secret-qr-code-xyz"));
            assert!(stdout.contains("有效 60 秒"));
            assert!(stdout.contains('█'));
            assert!(stdout.contains("已扫码，请在手机钉钉点击「确认登录」……"));
            assert!(stdout.contains("已确认登录，正在校验身份并导入缓存……"));

            assert_eq!(
                save_imported_result(
                    service.import_auth_token("other", &token),
                    TOKEN_IMPORT_SPEC.saved,
                    TOKEN_IMPORT_SPEC.invalid_secret,
                    &mut Vec::new(),
                    &mut Vec::new(),
                ),
                1
            );
            assert!(!store.path().exists());
        }

        let mut out = Vec::new();
        let mut err = Vec::new();
        assert_eq!(
            save_imported_result(
                service.import_auth_token("fixture", "synthetic-qr-token"),
                TOKEN_IMPORT_SPEC.saved,
                TOKEN_IMPORT_SPEC.invalid_secret,
                &mut out,
                &mut err,
            ),
            0
        );
        assert!(err.is_empty());
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "认证令牌已验证并保存至受保护缓存。\n"
        );
        assert_eq!(
            store.get("fixture").unwrap().unwrap().token,
            "synthetic-qr-token"
        );
    }

    #[test]
    fn cookie_import_verifies_owner_and_never_saves_raw_cookie() {
        use swu_core::auth::{AuthError, AuthFailureReason};

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(FileTokenStore::new(dir.path().join("cache")));
        let service = service(Arc::new(AtomicUsize::new(0)))
            .with_token_store(store.clone())
            .with_cookie_authenticator(|cookie, _| {
                if cookie == "TGC=valid-cookie" {
                    Ok("exchanged-bearer-token".into())
                } else {
                    Err(AuthError::from(AuthFailureReason::CredentialRejected))
                }
            });

        let mut err = Vec::new();
        assert_eq!(
            save_imported_result(
                service.import_from_cas_cookie("fixture", "TGC=bad"),
                COOKIE_IMPORT_SPEC.saved,
                COOKIE_IMPORT_SPEC.invalid_secret,
                &mut Vec::new(),
                &mut err,
            ),
            1
        );
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "浏览器 Cookie 校验失败，未写入缓存。\n"
        );
        assert!(!store.path().exists());

        assert_eq!(
            save_imported_result(
                service.import_from_cas_cookie("other", "TGC=valid-cookie"),
                COOKIE_IMPORT_SPEC.saved,
                COOKIE_IMPORT_SPEC.invalid_secret,
                &mut Vec::new(),
                &mut Vec::new(),
            ),
            1
        );
        assert!(!store.path().exists());

        let mut out = Vec::new();
        let mut err = Vec::new();
        assert_eq!(
            save_imported_result(
                service.import_from_cas_cookie("fixture", "TGC=valid-cookie"),
                COOKIE_IMPORT_SPEC.saved,
                COOKIE_IMPORT_SPEC.invalid_secret,
                &mut out,
                &mut err,
            ),
            0
        );
        assert!(err.is_empty());
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "已通过浏览器 Cookie 验证身份并保存临时令牌至受保护缓存。\n"
        );
        assert_eq!(
            store.get("fixture").unwrap().unwrap().token,
            "exchanged-bearer-token"
        );
    }
}
