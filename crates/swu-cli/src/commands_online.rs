//! Formal check-in execution, retry jitter, coordinate history wiring, and status persistence.

use std::env;
use std::ffi::OsStr;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use swu_core::client::{HttpSwuClient, SwuApiClient};
use swu_core::coordinate_history::{CoordinateHistoryStore, FileCoordinateHistoryStore};
use swu_core::login::CaptchaProvider;
use swu_core::service::{
    CheckinService, DEFAULT_MAX_ATTEMPTS, DEFAULT_RETRY_DELAY_SECS, TokenStore,
};
use swu_core::status::CheckinStatus;
use swu_platform::storage::record_run_status;
use swu_platform::token_store::FileTokenStore;

use crate::interactive::{self, expand_tilde, expand_tilde_with};

static JITTER_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Resolve the compiled-in local OCR engine when the `ocr` feature is enabled.
pub(crate) fn default_captcha_provider() -> Option<Arc<dyn CaptchaProvider>> {
    #[cfg(feature = "ocr")]
    {
        swu_ocr::OcrEngine::from_default_location()
            .ok()
            .map(|engine| Arc::new(engine) as Arc<dyn CaptchaProvider>)
    }
    #[cfg(not(feature = "ocr"))]
    {
        None
    }
}

pub(crate) fn default_history_path() -> Option<PathBuf> {
    resolve_history_path_with(
        env::var_os("SWUDK_COORD_HISTORY_FILE").as_deref(),
        env::var_os("SWUDK_STATUS_FILE").as_deref(),
        env::var_os("LOCALAPPDATA").as_deref(),
        env::var_os("XDG_CACHE_HOME").as_deref(),
        env::home_dir().as_deref(),
        cfg!(windows),
    )
}

fn non_empty_path(value: Option<&OsStr>) -> Option<&Path> {
    value.filter(|v| !v.is_empty()).map(Path::new)
}

fn resolve_history_path_with(
    coord_history_file: Option<&OsStr>,
    status_file: Option<&OsStr>,
    local_app_data: Option<&OsStr>,
    xdg_cache_home: Option<&OsStr>,
    home_dir: Option<&Path>,
    is_windows: bool,
) -> Option<PathBuf> {
    if let Some(explicit) = non_empty_path(coord_history_file) {
        return Some(expand_tilde_with(explicit, home_dir));
    }
    if let Some(status) = non_empty_path(status_file) {
        let expanded = expand_tilde_with(status, home_dir);
        let parent = expanded.parent().unwrap_or(Path::new("."));
        return Some(parent.join("coordinate-history.json"));
    }
    if is_windows {
        if let Some(local) = non_empty_path(local_app_data) {
            return Some(local.join("SWUCheckin").join("coordinate-history.json"));
        }
        return home_dir.map(|home| {
            home.join("AppData")
                .join("Local")
                .join("SWUCheckin")
                .join("coordinate-history.json")
        });
    }
    let root = if let Some(cache) = non_empty_path(xdg_cache_home) {
        expand_tilde_with(cache, home_dir)
    } else {
        home_dir?.join(".cache")
    };
    Some(root.join("swu-checkin").join("coordinate-history.json"))
}

pub(crate) fn status_file_path() -> Option<PathBuf> {
    env::var_os("SWUDK_STATUS_FILE")
        .filter(|p| !p.is_empty())
        .map(|p| expand_tilde(Path::new(&p)))
}

pub(crate) fn parse_positive_u32(raw: Option<&str>, default: u32) -> u32 {
    raw.and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(default)
}

pub(crate) fn parse_positive_u64(raw: Option<&str>, default: u64) -> u64 {
    raw.and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(default)
}

/// Spread concurrent retries over `[0.0, 0.25) * base`, matching Python `random_retry_jitter`.
pub(crate) fn random_retry_jitter(base: Duration) -> Duration {
    if base.is_zero() {
        return Duration::ZERO;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let pid = u64::from(std::process::id());
    let seq = JITTER_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut x = nanos ^ pid.rotate_left(21) ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    let unit = ((x >> 11) as f64) * (1.0 / ((1u64 << 53) as f64));
    let quarter = base / 4;
    quarter.mul_f64(unit).min(quarter)
}

pub(crate) fn configure_client_factory(
    service: CheckinService,
    history_path: Option<PathBuf>,
) -> CheckinService {
    let history_store = history_path.map(|path| {
        Arc::new(FileCoordinateHistoryStore::new(path)) as Arc<dyn CoordinateHistoryStore>
    });
    service.with_client_factory(move |token, timeout| {
        let mut client = HttpSwuClient::new(token, timeout)?;
        if let Some(store) = &history_store {
            client = client.with_coordinate_history(Arc::clone(store));
        }
        Ok(Box::new(client) as Box<dyn SwuApiClient>)
    })
}

pub(crate) fn build_online_service(
    json: bool,
    captcha_provider: Option<Arc<dyn CaptchaProvider>>,
    history_path: Option<PathBuf>,
    token_store: Option<Arc<dyn TokenStore>>,
    auth_token: Option<String>,
    with_jitter: bool,
) -> CheckinService {
    let mut service = configure_client_factory(CheckinService::new(), history_path)
        .with_timeout(Duration::from_secs(10))
        .with_auth_token(auth_token)
        .with_diagnostic(move |msg| {
            if json {
                eprintln!("{msg}");
            } else {
                println!("{msg}");
            }
        });
    if let Some(provider) = captcha_provider {
        service = service.with_captcha_provider(provider);
    }
    if let Some(store) = token_store {
        service = service.with_token_store(store);
    }
    if with_jitter {
        service = service.with_retry_jitter(random_retry_jitter);
    }
    service
}

pub(crate) fn run_formal(json: bool) -> i32 {
    let creds = interactive::read_credentials(json, true);
    let token_store = FileTokenStore::default_location()
        .ok()
        .map(|store| Arc::new(store) as Arc<dyn TokenStore>);
    let service = build_online_service(
        json,
        default_captcha_provider(),
        default_history_path(),
        token_store,
        creds.auth_token,
        true,
    );
    let max_attempts = parse_positive_u32(
        env::var("SWUDK_MAX_ATTEMPTS").ok().as_deref(),
        DEFAULT_MAX_ATTEMPTS,
    );
    let retry_delay_secs = parse_positive_u64(
        env::var("SWUDK_RETRY_DELAY").ok().as_deref(),
        DEFAULT_RETRY_DELAY_SECS,
    );
    let status_file = status_file_path();
    let mut stdout = io::stdout();
    let mut stderr = io::stderr();
    run_formal_with_service(
        service,
        &creds.username,
        &creds.password,
        max_attempts,
        retry_delay_secs,
        json,
        status_file.as_deref(),
        &mut stdout,
        &mut stderr,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_formal_with_service(
    service: CheckinService,
    username: &str,
    password: &str,
    max_attempts: u32,
    retry_delay_secs: u64,
    json: bool,
    status_file: Option<&Path>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let result = service.run_checkin(username, password, max_attempts, retry_delay_secs);
    let status = CheckinStatus::from_code(result.code);
    if let Some(path) = status_file
        && let Some(status) = status
        && record_run_status(path, status).is_err()
    {
        let _ = writeln!(err, "状态记录失败：StatusStorageError");
    }
    if json {
        let _ = writeln!(out, "{}", result.to_json_compact());
    } else {
        let _ = writeln!(out, "[{}] {}", result.code, result.message);
    }
    i32::from(!status.is_some_and(CheckinStatus::is_successful_checkin))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;
    use swu_core::api_models::{DormitoryInfo, JsonId, LeaveRecords, StudentProfile, Transition};
    use swu_core::client::ClientError;
    use swu_core::login::CaptchaProviderError;
    use swu_core::models::{CheckinResult, RunMode};
    use swu_platform::storage::load_run_status;

    struct MockCaptcha(Mutex<Vec<&'static str>>);
    impl CaptchaProvider for MockCaptcha {
        fn solve(&self, image_bytes: &[u8]) -> Result<Option<String>, CaptchaProviderError> {
            assert!(!image_bytes.is_empty());
            Ok(Some(
                self.0.lock().unwrap().pop().unwrap_or("ab12").to_owned(),
            ))
        }
    }

    struct RetryClient {
        transition_calls: Arc<AtomicUsize>,
        submit_calls: Arc<AtomicUsize>,
        behavior: &'static str,
    }
    impl SwuApiClient for RetryClient {
        fn get_student_profile(&self) -> Result<StudentProfile, ClientError> {
            Ok(StudentProfile {
                student_id: "20260001".into(),
            })
        }
        fn get_leave_record_set(&self) -> Result<LeaveRecords, ClientError> {
            Ok(match self.behavior {
                "on_leave" => LeaveRecords::from_items(&[serde_json::json!({
                    "lcztmc": "已同意",
                    "kssj": "2000-01-01 00:00",
                    "jssj": "2099-12-31 23:59"
                })]),
                _ => LeaveRecords::default(),
            })
        }
        fn get_dormitory_info(&self) -> Result<DormitoryInfo, ClientError> {
            Ok(DormitoryInfo {
                latitude: 29.8215,
                longitude: 106.4255,
                building: "fixture".into(),
                room: "101".into(),
            })
        }
        fn get_transition(&self) -> Result<Option<Transition>, ClientError> {
            let n = self.transition_calls.fetch_add(1, Ordering::Relaxed);
            match self.behavior {
                "always_no_task" => Ok(None),
                "already_checked_in" => Ok(Some(Transition {
                    record_id: Some(JsonId::Int(1)),
                    form_id: Some(JsonId::Int(1)),
                    checkin_status: "已签到".into(),
                })),
                "no_task_then_success" => {
                    if n == 0 {
                        Ok(None)
                    } else if self.submit_calls.load(Ordering::Relaxed) == 0 {
                        Ok(Some(Transition {
                            record_id: Some(JsonId::Int(1)),
                            form_id: Some(JsonId::Int(1)),
                            checkin_status: "未签到".into(),
                        }))
                    } else {
                        Ok(Some(Transition {
                            record_id: Some(JsonId::Int(1)),
                            form_id: Some(JsonId::Int(1)),
                            checkin_status: "已签到".into(),
                        }))
                    }
                }
                _ => Ok(None),
            }
        }
        fn submit_checkin_form(&self, _: &JsonId, _: &Value) -> Result<Value, ClientError> {
            self.submit_calls.fetch_add(1, Ordering::Relaxed);
            Ok(serde_json::json!({"code": 200}))
        }
    }

    #[test]
    fn default_captcha_provider_is_none_and_custom_provider_can_be_injected() {
        assert!(default_captcha_provider().is_none());
        let no_ocr_service =
            build_online_service(false, default_captcha_provider(), None, None, None, false);
        let mut out = Vec::new();
        let mut err = Vec::new();
        let exit = run_formal_with_service(
            no_ocr_service,
            "20260001",
            "password",
            1,
            1,
            false,
            None,
            &mut out,
            &mut err,
        );
        assert_eq!(exit, 1);
        assert_eq!(String::from_utf8(out).unwrap(), "[3] 登录失败\n");

        let provider: Arc<dyn CaptchaProvider> = Arc::new(MockCaptcha(Mutex::new(vec!["xy99"])));
        assert_eq!(
            provider.solve(b"png-bytes").unwrap().as_deref(),
            Some("xy99")
        );
        let _service = build_online_service(false, Some(provider), None, None, None, true);
    }

    #[test]
    fn env_positive_parsers_fallback_on_non_positive_or_invalid_inputs() {
        for bad in [
            None,
            Some(""),
            Some("  "),
            Some("0"),
            Some("-3"),
            Some("abc"),
        ] {
            assert_eq!(parse_positive_u32(bad, 3), 3);
            assert_eq!(parse_positive_u64(bad, 8), 8);
        }
        assert_eq!(parse_positive_u32(Some(" 5 "), 3), 5);
        assert_eq!(parse_positive_u64(Some(" 12 "), 8), 12);
    }

    #[test]
    fn retry_jitter_is_bounded_by_quarter_wait() {
        assert_eq!(random_retry_jitter(Duration::ZERO), Duration::ZERO);
        let base = Duration::from_secs(8);
        for _ in 0..32 {
            let jitter = random_retry_jitter(base);
            assert!(jitter <= Duration::from_secs(2));
        }
        let max_jitter = random_retry_jitter(Duration::MAX);
        assert!(max_jitter <= Duration::MAX / 4);
    }

    #[test]
    fn coordinate_history_path_precedence_matches_python_contract() {
        let home = Path::new("/home/tester");
        assert_eq!(
            resolve_history_path_with(
                Some(OsStr::new("~/custom/history.json")),
                Some(OsStr::new("/var/lib/swu-checkin/status.json")),
                Some(OsStr::new("C:/LocalAppData")),
                Some(OsStr::new("/xdg")),
                Some(home),
                false,
            ),
            Some(home.join("custom/history.json"))
        );
        assert_eq!(
            resolve_history_path_with(
                None,
                Some(OsStr::new("/var/lib/swu-checkin/status.json")),
                Some(OsStr::new("C:/LocalAppData")),
                Some(OsStr::new("/xdg")),
                Some(home),
                false,
            ),
            Some(PathBuf::from(
                "/var/lib/swu-checkin/coordinate-history.json"
            ))
        );
        assert_eq!(
            resolve_history_path_with(
                None,
                None,
                Some(OsStr::new("C:/Users/Alice/AppData/Local")),
                None,
                Some(home),
                true,
            ),
            Some(PathBuf::from(
                "C:/Users/Alice/AppData/Local/SWUCheckin/coordinate-history.json"
            ))
        );
        assert_eq!(
            resolve_history_path_with(None, None, None, None, Some(home), true),
            Some(home.join("AppData/Local/SWUCheckin/coordinate-history.json"))
        );
        assert_eq!(
            resolve_history_path_with(
                None,
                None,
                None,
                Some(OsStr::new("~/.cache-custom")),
                Some(home),
                false,
            ),
            Some(home.join(".cache-custom/swu-checkin/coordinate-history.json"))
        );
        assert_eq!(
            resolve_history_path_with(None, None, None, None, Some(home), false),
            Some(home.join(".cache/swu-checkin/coordinate-history.json"))
        );
    }

    #[test]
    fn formal_run_retries_with_jitter_redirects_json_diagnostics_and_records_status() {
        let dir = tempfile::tempdir().unwrap();
        let status_file = dir.path().join("status.json");
        let sleeps = Arc::new(Mutex::new(Vec::new()));
        let sleeps_ref = sleeps.clone();
        let diags = Arc::new(Mutex::new(Vec::new()));
        let diags_ref = diags.clone();
        let transitions = Arc::new(AtomicUsize::new(0));
        let submits = Arc::new(AtomicUsize::new(0));

        let service = CheckinService::new()
            .with_auth_token(Some("synthetic-token".into()))
            .with_client_factory({
                let transitions = transitions.clone();
                let submits = submits.clone();
                move |_, _| {
                    Ok(Box::new(RetryClient {
                        transition_calls: transitions.clone(),
                        submit_calls: submits.clone(),
                        behavior: "no_task_then_success",
                    }))
                }
            })
            .with_sleep(move |d| sleeps_ref.lock().unwrap().push(d))
            .with_retry_jitter(random_retry_jitter)
            .with_diagnostic(move |msg| diags_ref.lock().unwrap().push(msg.to_owned()));

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_formal_with_service(
            service,
            "20260001",
            "",
            3,
            8,
            true,
            Some(&status_file),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 0);
        assert!(err.is_empty());
        let stdout_text = String::from_utf8(out).unwrap();
        assert_eq!(stdout_text.lines().count(), 1);
        let parsed = CheckinResult::from_json_str(stdout_text.trim()).unwrap();
        assert_eq!(parsed.mode, RunMode::Checkin);
        assert_eq!(parsed.code, 1);
        assert_eq!(parsed.attempts, 2);
        assert_eq!(submits.load(Ordering::Relaxed), 1);
        let recorded_sleeps = sleeps.lock().unwrap();
        assert_eq!(recorded_sleeps.len(), 1);
        assert!(recorded_sleeps[0] >= Duration::from_secs(8));
        assert!(recorded_sleeps[0] <= Duration::from_secs(10));
        assert!(
            diags
                .lock()
                .unwrap()
                .iter()
                .any(|m| m.contains("第 1/3 次失败"))
        );
        let stored = load_run_status(&status_file).unwrap().unwrap();
        assert!(stored.successful);
        assert_eq!(stored.attempts.len(), 1);
        assert_eq!(stored.attempts[0].code, 1);
    }

    #[test]
    fn formal_run_status_failure_never_changes_exit_code_and_exit_codes_match_python() {
        let dir = tempfile::tempdir().unwrap();
        let bad_status_dir = dir.path().join("status-is-a-directory");
        std::fs::create_dir(&bad_status_dir).unwrap();

        for (behavior, expected_exit, expected_code) in [
            ("already_checked_in", 0, 2),
            ("on_leave", 0, 5),
            ("always_no_task", 1, 0),
        ] {
            let service = CheckinService::new()
                .with_auth_token(Some("synthetic-token".into()))
                .with_client_factory(move |_, _| {
                    Ok(Box::new(RetryClient {
                        transition_calls: Arc::new(AtomicUsize::new(0)),
                        submit_calls: Arc::new(AtomicUsize::new(0)),
                        behavior,
                    }))
                })
                .with_sleep(|_| {});
            let mut out = Vec::new();
            let mut err = Vec::new();
            let exit = run_formal_with_service(
                service,
                "20260001",
                "",
                2,
                1,
                false,
                Some(&bad_status_dir),
                &mut out,
                &mut err,
            );
            assert_eq!(exit, expected_exit);
            assert_eq!(
                String::from_utf8(err).unwrap(),
                "状态记录失败：StatusStorageError\n"
            );
            let out_text = String::from_utf8(out).unwrap();
            assert!(out_text.starts_with(&format!("[{expected_code}] ")));
        }
    }
}
