//! Shared desktop service adapter; no platform-specific storage or scheduling.

use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use swu_core::login::CaptchaProvider;
use swu_core::models::{CheckinResult, RunMode};
use swu_core::qr_login::{QrLoginConfig, QrLoginError, QrLoginEvent, authenticate_dingtalk_qr};
use swu_core::service::{
    CachedToken, CheckinService, DEFAULT_MAX_ATTEMPTS, DEFAULT_RETRY_DELAY_SECS, ImportTokenError,
    TokenStore,
};
use swu_core::status::CheckinStatus;
use swu_platform::lock::RuntimeLock;
use swu_platform::paths::default_lock_path;
use swu_platform::storage::{load_run_status, record_run_status};
use swu_platform::token_store::FileTokenStore;

use crate::errors::{DesktopError, DesktopErrorCode};

pub const STATUS_SAVE_WARNING: &str =
    "签到结果已返回，但本地状态未能保存。请查看本次结果，勿盲目重复提交。";

/// Deterministic 100x40 grayscale PNG encoded with Pillow `Image.new("L", (100, 40), 255)`.
const SYNTHETIC_WHITE_100X40_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x64, 0x00, 0x00, 0x00, 0x28, 0x08, 0x00, 0x00, 0x00, 0x00, 0x2D, 0x13, 0x00,
    0x9F, 0x00, 0x00, 0x00, 0x3B, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0xED, 0xD0, 0x31, 0x0D, 0x00,
    0x20, 0x00, 0xC0, 0x30, 0xC0, 0xBF, 0x67, 0xD0, 0xD0, 0x03, 0x0E, 0xB2, 0x1A, 0x58, 0xB2, 0xB9,
    0xC7, 0x7D, 0xEB, 0x41, 0x63, 0x14, 0x21, 0xED, 0x22, 0xED, 0x22, 0xED, 0x22, 0xED, 0x22, 0xED,
    0x22, 0xED, 0x22, 0xED, 0x22, 0xED, 0x22, 0xED, 0x22, 0xED, 0x22, 0xED, 0x22, 0xFF, 0xEC, 0x3A,
    0x3F, 0x4F, 0x01, 0x4F, 0x16, 0xAB, 0x15, 0x4E, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44,
    0xAE, 0x42, 0x60, 0x82,
];

/// Resolve the default local OCR provider without triggering ORT loading until first captcha solve.
pub(crate) fn default_desktop_captcha_provider() -> Option<Arc<dyn CaptchaProvider>> {
    swu_ocr::OcrEngine::from_default_location()
        .ok()
        .map(|engine| Arc::new(engine) as Arc<dyn CaptchaProvider>)
}

/// Exercise local OCR inference during `--self-test` when bundled assets exist or `SWU_OCR_DIR` is set.
pub(crate) fn default_ocr_self_test() -> Result<(), ()> {
    let explicit_dir =
        std::env::var_os("SWU_OCR_DIR").is_some_and(|v| !v.to_string_lossy().trim().is_empty());
    eval_ocr_self_test(explicit_dir, swu_ocr::OcrEngine::from_default_location)
}

fn eval_ocr_self_test(
    explicit_dir: bool,
    loader: impl FnOnce() -> Result<swu_ocr::OcrEngine, swu_ocr::OcrError>,
) -> Result<(), ()> {
    match loader() {
        Ok(engine) => {
            let _ = engine
                .classify(SYNTHETIC_WHITE_100X40_PNG)
                .map_err(|_| ())?;
            Ok(())
        }
        Err(swu_ocr::OcrError::AssetNotFound) if !explicit_dir => Ok(()),
        Err(_) => Err(()),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OperationError {
    Desktop(DesktopError),
    LockBusy,
    LockUnavailable,
}

impl From<DesktopError> for OperationError {
    fn from(err: DesktopError) -> Self {
        Self::Desktop(err)
    }
}

impl From<DesktopErrorCode> for OperationError {
    fn from(code: DesktopErrorCode) -> Self {
        Self::Desktop(DesktopError::new(code))
    }
}

impl fmt::Display for OperationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Desktop(err) => err.fmt(f),
            Self::LockBusy => f.write_str("已有签到任务正在运行，本次未重复提交。"),
            Self::LockUnavailable => f.write_str("无法安全获取签到运行锁，本次未执行。"),
        }
    }
}

impl std::error::Error for OperationError {}

type ServiceCustomizer = Arc<dyn Fn(CheckinService) -> CheckinService + Send + Sync>;
type StatusRecorder = Arc<dyn Fn(&Path, CheckinStatus) -> Result<(), ()> + Send + Sync>;
pub type QrAuthenticator = Arc<
    dyn Fn(&AtomicBool, &mut dyn FnMut(QrLoginEvent)) -> Result<String, QrLoginError> + Send + Sync,
>;

const fn map_import_token_error(err: ImportTokenError) -> DesktopError {
    let code = match err {
        ImportTokenError::Auth(_) => DesktopErrorCode::SessionImportRejected,
        ImportTokenError::Store(_) => DesktopErrorCode::SessionStoreFailed,
    };
    DesktopError::new(code)
}

const fn map_qr_login_error(err: QrLoginError) -> DesktopError {
    let code = match err {
        QrLoginError::Cancelled => DesktopErrorCode::QrLoginCancelled,
        QrLoginError::Expired => DesktopErrorCode::QrLoginExpired,
        QrLoginError::DiscoveryFailed
        | QrLoginError::GenerateFailed
        | QrLoginError::CallbackRejected
        | QrLoginError::UntrustedRedirect
        | QrLoginError::TokenExchangeFailed
        | QrLoginError::NetworkError => DesktopErrorCode::QrLoginFailed,
    };
    DesktopError::new(code)
}

pub struct DesktopOperations {
    root: PathBuf,
    token_store: Arc<dyn TokenStore>,
    captcha_provider: Option<Arc<dyn CaptchaProvider>>,
    service_customizer: Option<ServiceCustomizer>,
    qr_authenticator: Option<QrAuthenticator>,
    lock_path: Option<PathBuf>,
    probe_only: Option<bool>,
    status_recorder: Option<StatusRecorder>,
    last_warning: Mutex<String>,
}

impl fmt::Debug for DesktopOperations {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DesktopOperations")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl DesktopOperations {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let token_store: Arc<dyn TokenStore> =
            Arc::new(FileTokenStore::new(root.join("auth-token-cache")));
        Self {
            root,
            token_store,
            captcha_provider: None,
            service_customizer: None,
            qr_authenticator: None,
            lock_path: None,
            probe_only: None,
            status_recorder: None,
            last_warning: Mutex::new(String::new()),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn token_store(&self) -> &Arc<dyn TokenStore> {
        &self.token_store
    }

    pub fn with_token_store(mut self, store: Arc<dyn TokenStore>) -> Self {
        self.token_store = store;
        self
    }

    pub fn with_captcha_provider(mut self, provider: Option<Arc<dyn CaptchaProvider>>) -> Self {
        self.captcha_provider = provider;
        self
    }

    pub fn with_service_customizer(
        mut self,
        customizer: impl Fn(CheckinService) -> CheckinService + Send + Sync + 'static,
    ) -> Self {
        self.service_customizer = Some(Arc::new(customizer));
        self
    }

    pub fn with_qr_authenticator(
        mut self,
        hook: impl Fn(&AtomicBool, &mut dyn FnMut(QrLoginEvent)) -> Result<String, QrLoginError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.qr_authenticator = Some(Arc::new(hook));
        self
    }

    pub fn with_lock_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.lock_path = Some(path.into());
        self
    }

    pub fn with_probe_only(mut self, probe_only: bool) -> Self {
        self.probe_only = Some(probe_only);
        self
    }

    pub fn with_status_recorder(
        mut self,
        recorder: impl Fn(&Path, CheckinStatus) -> Result<(), ()> + Send + Sync + 'static,
    ) -> Self {
        self.status_recorder = Some(Arc::new(recorder));
        self
    }

    pub fn last_warning(&self) -> String {
        self.last_warning
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    pub fn take_last_warning(&self) -> String {
        if let Ok(mut guard) = self.last_warning.lock() {
            std::mem::take(&mut *guard)
        } else {
            String::new()
        }
    }

    pub fn set_last_warning(&self, warning: impl Into<String>) {
        if let Ok(mut guard) = self.last_warning.lock() {
            *guard = warning.into();
        }
    }

    fn is_probe_only(&self) -> bool {
        self.probe_only.unwrap_or_else(|| {
            std::env::var_os("SWUDK_PROBE_ONLY").as_deref() == Some(OsStr::new("1"))
        })
    }

    fn build_service(&self) -> CheckinService {
        let mut service = CheckinService::new()
            .with_timeout(Duration::from_secs(10))
            .with_token_store(Arc::clone(&self.token_store));
        if let Some(provider) = &self.captcha_provider {
            service = service.with_captcha_provider(Arc::clone(provider));
        }
        if let Some(customizer) = &self.service_customizer {
            service = customizer(service);
        }
        service
    }

    pub fn bound_session(&self, username: &str) -> Option<CachedToken> {
        let trimmed = username.trim();
        if trimmed.is_empty() {
            return None;
        }
        self.token_store
            .get(trimmed)
            .ok()
            .flatten()
            .filter(|record| record.student_id == trimmed && !record.token.is_empty())
    }

    pub fn has_cached_token(&self, username: &str) -> bool {
        self.bound_session(username).is_some()
    }

    pub fn clear_cached_token(&self, username: &str) -> Result<(), DesktopError> {
        let trimmed = username.trim();
        if trimmed.is_empty() {
            return Err(DesktopError::new(DesktopErrorCode::CredentialsEmpty));
        }
        self.token_store
            .delete(trimmed)
            .map_err(|_| DesktopError::new(DesktopErrorCode::SessionClearFailed))
    }

    pub fn import_auth_token(&self, username: &str, token: &str) -> Result<(), DesktopError> {
        let trimmed = username.trim();
        if trimmed.is_empty() {
            return Err(DesktopError::new(DesktopErrorCode::CredentialsEmpty));
        }
        self.build_service()
            .import_auth_token(trimmed, token)
            .map(|_| ())
            .map_err(map_import_token_error)
    }

    pub fn import_cas_cookie(&self, username: &str, raw_cookie: &str) -> Result<(), DesktopError> {
        let trimmed = username.trim();
        if trimmed.is_empty() {
            return Err(DesktopError::new(DesktopErrorCode::CredentialsEmpty));
        }
        self.build_service()
            .import_from_cas_cookie(trimmed, raw_cookie)
            .map(|_| ())
            .map_err(map_import_token_error)
    }

    pub fn run_qr_login(
        &self,
        username: &str,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(QrLoginEvent),
    ) -> Result<(), DesktopError> {
        let trimmed = username.trim();
        if trimmed.is_empty() {
            return Err(DesktopError::new(DesktopErrorCode::CredentialsEmpty));
        }
        let qr_result = match &self.qr_authenticator {
            Some(hook) => hook(cancel, on_event),
            None => authenticate_dingtalk_qr(QrLoginConfig::default(), cancel, on_event),
        };
        let token = qr_result.map_err(map_qr_login_error)?;
        if cancel.load(Ordering::Acquire) {
            return Err(DesktopError::new(DesktopErrorCode::QrLoginCancelled));
        }
        self.import_auth_token(trimmed, &token)
    }

    pub fn diagnose(&self, username: &str, password: &str) -> bool {
        let trimmed = username.trim();
        if trimmed.is_empty() {
            return false;
        }
        let service = if password.is_empty() {
            let Some(record) = self.bound_session(trimmed) else {
                return false;
            };
            self.build_service().with_auth_token(Some(record.token))
        } else {
            self.build_service()
        };
        let report = service.diagnose(trimmed, password, false, false);
        report.authentication
            && report.leave_policy
            && report.student_profile
            && report.dormitory_schema
            && report.checkin_api
    }

    pub fn probe(&self, username: &str, password: &str) -> CheckinResult {
        self.build_service().run_probe(username.trim(), password)
    }

    pub fn check_in(
        &self,
        username: &str,
        password: &str,
    ) -> Result<CheckinResult, OperationError> {
        let trimmed = username.trim();
        if trimmed.is_empty() || (password.is_empty() && !self.has_cached_token(trimmed)) {
            return Err(DesktopErrorCode::CredentialsEmpty.into());
        }
        if self.is_probe_only() {
            return Err(OperationError::Desktop(DesktopError::new(
                DesktopErrorCode::ReadonlyEnabled,
            )));
        }

        let lock_path = match &self.lock_path {
            Some(path) => path.clone(),
            None => default_lock_path().map_err(|_| OperationError::LockUnavailable)?,
        };
        let _guard = RuntimeLock::acquire(&lock_path)
            .map_err(|_| OperationError::LockUnavailable)?
            .ok_or(OperationError::LockBusy)?;

        let result = self.build_service().run_checkin(
            trimmed,
            password,
            DEFAULT_MAX_ATTEMPTS,
            DEFAULT_RETRY_DELAY_SECS,
        );
        self.set_last_warning(String::new());

        let status_path = self.root.join("status.json");
        let status = CheckinStatus::from_code(result.code).unwrap_or(CheckinStatus::DataError);
        let save_result = match &self.status_recorder {
            Some(recorder) => recorder(&status_path, status),
            None => record_run_status(&status_path, status).map_err(|_| ()),
        };
        if save_result.is_err() {
            // The remote outcome is preserved even when local disk/state is damaged.
            self.set_last_warning(STATUS_SAVE_WARNING);
        }
        Ok(result)
    }

    pub fn status_text(&self) -> String {
        let mut lines = Vec::new();
        match load_run_status(&self.root.join("status.json")) {
            Ok(Some(status)) if !status.attempts.is_empty() => {
                if let Some(last) = status.attempts.last() {
                    lines.push(format!("最近正式执行：{}　{}", last.at, last.message));
                }
            }
            Ok(_) => lines.push("尚无本地正式签到记录".to_owned()),
            Err(_) => lines.push("本地签到状态损坏或不可读取；这不代表学校签到失败".to_owned()),
        }

        let last_run_path = self.root.join("desktop-last-run.json");
        match fs::read_to_string(&last_run_path) {
            Ok(raw) => match parse_last_run_record(&raw) {
                Ok(Some((at, result))) => {
                    let label = match result.mode {
                        RunMode::Probe => "只读检测",
                        RunMode::Checkin => "正式签到",
                    };
                    lines.push(format!("最近定时{label}：{at}　{}", result.message));
                }
                Ok(None) => {}
                Err(()) => lines.push("最近定时结果不可读取".to_owned()),
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(_) => lines.push("最近定时结果不可读取".to_owned()),
        }
        lines.join("\n")
    }
}

fn parse_last_run_record(raw: &str) -> Result<Option<(String, CheckinResult)>, ()> {
    let value: Value = serde_json::from_str(raw).map_err(|_| ())?;
    let Some(object) = value.as_object() else {
        return Ok(None);
    };
    let Some(Value::String(at)) = object.get("at") else {
        return Ok(None);
    };
    let result_val = object.get("result").ok_or(())?;
    let result_json = serde_json::to_string(result_val).map_err(|_| ())?;
    let result = CheckinResult::from_json_str(&result_json).map_err(|_| ())?;
    Ok(Some((at.clone(), result)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use swu_core::api_models::{DormitoryInfo, JsonId, LeaveRecords, StudentProfile, Transition};
    use swu_core::auth::{AuthError, AuthFailureReason};
    use swu_core::client::{ClientError, SwuApiClient};
    use swu_core::service::MemoryTokenStore;
    use swu_ocr::{OcrConfig, OcrEngine, OcrError};

    #[derive(Clone)]
    struct StubClient {
        student_id: String,
        profile_error: Option<ClientError>,
        submit_count: Arc<AtomicUsize>,
        checked_in: Arc<Mutex<bool>>,
    }

    impl StubClient {
        fn pending(student_id: &str) -> Self {
            Self {
                student_id: student_id.to_owned(),
                profile_error: None,
                submit_count: Arc::new(AtomicUsize::new(0)),
                checked_in: Arc::new(Mutex::new(false)),
            }
        }

        fn unauthorized() -> Self {
            Self {
                student_id: "unused".to_owned(),
                profile_error: Some(ClientError::HttpStatus(401)),
                submit_count: Arc::new(AtomicUsize::new(0)),
                checked_in: Arc::new(Mutex::new(false)),
            }
        }
    }

    impl SwuApiClient for StubClient {
        fn get_student_profile(&self) -> Result<StudentProfile, ClientError> {
            if let Some(err) = &self.profile_error {
                return Err(*err);
            }
            Ok(StudentProfile {
                student_id: self.student_id.clone(),
            })
        }

        fn get_dormitory_info(&self) -> Result<DormitoryInfo, ClientError> {
            Ok(DormitoryInfo {
                latitude: 29.8,
                longitude: 106.4,
                building: "橘园一舍".to_owned(),
                room: "101".to_owned(),
            })
        }

        fn get_transition(&self) -> Result<Option<Transition>, ClientError> {
            if *self.checked_in.lock().unwrap() {
                Ok(Some(Transition {
                    record_id: Some(JsonId::Str("rec-1".to_owned())),
                    form_id: Some(JsonId::Str("form-1".to_owned())),
                    checkin_status: "已签到".to_owned(),
                }))
            } else {
                Ok(Some(Transition {
                    record_id: Some(JsonId::Str("rec-1".to_owned())),
                    form_id: Some(JsonId::Str("form-1".to_owned())),
                    checkin_status: "未签到".to_owned(),
                }))
            }
        }

        fn get_leave_record_set(&self) -> Result<LeaveRecords, ClientError> {
            Ok(LeaveRecords::default())
        }

        fn submit_checkin_form(
            &self,
            _form_id: &JsonId,
            _payload: &Value,
        ) -> Result<Value, ClientError> {
            self.submit_count.fetch_add(1, Ordering::Relaxed);
            *self.checked_in.lock().unwrap() = true;
            Ok(serde_json::json!({ "code": 200 }))
        }
    }

    struct FailingTokenStore;

    impl TokenStore for FailingTokenStore {
        fn get(
            &self,
            _username: &str,
        ) -> Result<Option<CachedToken>, swu_core::service::TokenStoreError> {
            Ok(None)
        }

        fn save(
            &self,
            _username: &str,
            _token: &str,
            _student_id: &str,
        ) -> Result<(), swu_core::service::TokenStoreError> {
            Err(swu_core::service::TokenStoreError)
        }

        fn delete(&self, _username: &str) -> Result<(), swu_core::service::TokenStoreError> {
            Err(swu_core::service::TokenStoreError)
        }
    }

    #[test]
    fn ocr_self_test_allows_unbundled_default_absence_and_fails_closed_otherwise() {
        assert_eq!(
            eval_ocr_self_test(false, || Err(OcrError::AssetNotFound)),
            Ok(())
        );
        assert_eq!(
            eval_ocr_self_test(true, || Err(OcrError::AssetNotFound)),
            Err(())
        );
        assert_eq!(
            eval_ocr_self_test(false, || Err(OcrError::AssetIntegrity)),
            Err(())
        );

        let dir = tempfile::tempdir().unwrap();
        let config = OcrConfig {
            ort_dylib_path: Some(dir.path().join("missing.dll")),
            model_path: dir.path().join("common_old.onnx"),
            charset_path: dir.path().join("charset.json"),
        };
        std::fs::write(&config.model_path, b"not-onnx").unwrap();
        std::fs::write(&config.charset_path, br#"["","a"]"#).unwrap();
        let engine = OcrEngine::new(config).unwrap();
        assert_eq!(eval_ocr_self_test(true, || Ok(engine)), Err(()));
    }

    #[test]
    fn session_import_cookie_exchange_and_clear_map_closed_errors() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(MemoryTokenStore::default());
        let ops = DesktopOperations::new(dir.path().join("app"))
            .with_token_store(Arc::clone(&store) as Arc<_>)
            .with_service_customizer(|svc| {
                svc.with_cookie_authenticator(|raw, _| {
                    if raw.contains("TGC=valid") {
                        Ok("cookie-derived-token".to_owned())
                    } else {
                        Err(AuthError::from(AuthFailureReason::CredentialRejected))
                    }
                })
                .with_client_factory(|tok, _| {
                    let student_id = match tok {
                        "valid-token" | "cookie-derived-token" => "20260001",
                        "other-token" => "20269999",
                        _ => return Err(ClientError::HttpStatus(401)),
                    };
                    Ok(Box::new(StubClient::pending(student_id)))
                })
            });

        assert_eq!(
            ops.import_auth_token("   ", "valid-token")
                .unwrap_err()
                .code,
            DesktopErrorCode::CredentialsEmpty
        );
        assert_eq!(
            ops.import_auth_token("20260001", "other-token")
                .unwrap_err()
                .code,
            DesktopErrorCode::SessionImportRejected
        );
        assert_eq!(
            ops.import_cas_cookie("20260001", "TGC=expired")
                .unwrap_err()
                .code,
            DesktopErrorCode::SessionImportRejected
        );
        assert!(!ops.has_cached_token("20260001"));

        ops.import_cas_cookie(" 20260001 ", "TGC=valid").unwrap();
        assert!(ops.has_cached_token("20260001"));
        assert_eq!(
            ops.bound_session("20260001").unwrap().token,
            "cookie-derived-token"
        );

        assert_eq!(
            ops.clear_cached_token(" ").unwrap_err().code,
            DesktopErrorCode::CredentialsEmpty
        );
        ops.clear_cached_token("20260001").unwrap();
        assert!(!ops.has_cached_token("20260001"));

        // Store errors map to SessionStoreFailed / SessionClearFailed.
        let failing_ops = DesktopOperations::new(dir.path().join("failing"))
            .with_token_store(Arc::new(FailingTokenStore))
            .with_service_customizer(|svc| {
                svc.with_client_factory(|_, _| Ok(Box::new(StubClient::pending("20260001"))))
            });
        assert_eq!(
            failing_ops
                .import_auth_token("20260001", "valid-token")
                .unwrap_err()
                .code,
            DesktopErrorCode::SessionStoreFailed
        );
        assert_eq!(
            failing_ops.clear_cached_token("20260001").unwrap_err().code,
            DesktopErrorCode::SessionClearFailed
        );
    }

    #[test]
    fn passwordless_diagnose_probe_and_checkin_use_bound_session_and_evict_expired_token() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(MemoryTokenStore::default());
        let client = StubClient::pending("20260001");
        let submits = Arc::clone(&client.submit_count);
        let token_valid = Arc::new(AtomicBool::new(true));
        let token_valid_flag = Arc::clone(&token_valid);

        let ops = DesktopOperations::new(dir.path().join("app"))
            .with_token_store(Arc::clone(&store) as Arc<_>)
            .with_lock_path(dir.path().join("run.lock"))
            .with_probe_only(false)
            .with_service_customizer(move |svc| {
                let c = client.clone();
                let valid = Arc::clone(&token_valid_flag);
                svc.with_client_factory(move |_, _| {
                    if valid.load(Ordering::Acquire) {
                        Ok(Box::new(c.clone()))
                    } else {
                        Ok(Box::new(StubClient::unauthorized()))
                    }
                })
                .with_sleep(|_| {})
            });

        // Without password or cached token, all operations fail closed cleanly.
        assert!(!ops.diagnose("20260001", ""));
        assert_eq!(
            ops.probe("20260001", "").code,
            CheckinStatus::DataError.code()
        );
        assert_eq!(
            ops.check_in("20260001", "").unwrap_err(),
            OperationError::Desktop(DesktopError::new(DesktopErrorCode::CredentialsEmpty))
        );
        assert_eq!(submits.load(Ordering::Relaxed), 0);

        // Import bound token -> passwordless diagnose, probe, and check_in all succeed.
        ops.import_auth_token("20260001", "good-tok").unwrap();
        assert!(ops.diagnose("20260001", ""));
        let probe_ok = ops.probe("20260001", "");
        assert_eq!(probe_ok.code, CheckinStatus::ProbePending.code());
        assert_eq!(submits.load(Ordering::Relaxed), 0);

        let checkin_ok = ops.check_in("20260001", "").unwrap();
        assert_eq!(checkin_ok.code, CheckinStatus::Success.code());
        assert_eq!(submits.load(Ordering::Relaxed), 1);

        // Readonly mode still blocks passwordless check_in when cached token exists.
        let ro_ops = DesktopOperations::new(dir.path().join("app"))
            .with_token_store(Arc::clone(&store) as Arc<_>)
            .with_lock_path(dir.path().join("run.lock"))
            .with_probe_only(true);
        assert_eq!(
            ro_ops.check_in("20260001", "").unwrap_err(),
            OperationError::Desktop(DesktopError::new(DesktopErrorCode::ReadonlyEnabled))
        );

        // Expired token: diagnose returns false WITHOUT mutating TokenStore,
        // while probe evicts the expired cached token automatically on 401.
        token_valid.store(false, Ordering::Release);
        assert!(!ops.diagnose("20260001", ""));
        assert!(ops.has_cached_token("20260001"));

        let probe_expired = ops.probe("20260001", "");
        assert_eq!(probe_expired.code, CheckinStatus::DataError.code());
        assert!(!ops.has_cached_token("20260001"));
    }

    #[test]
    fn qr_login_maps_events_errors_and_stores_validated_token() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(MemoryTokenStore::default());
        let ops = DesktopOperations::new(dir.path().join("app"))
            .with_token_store(Arc::clone(&store) as Arc<_>)
            .with_service_customizer(|svc| {
                svc.with_client_factory(|tok, _| {
                    let student_id = if tok == "qr-ok" {
                        "20260001"
                    } else {
                        "other-user"
                    };
                    Ok(Box::new(StubClient::pending(student_id)))
                })
            })
            .with_qr_authenticator(|cancel, on_event| {
                on_event(QrLoginEvent::QrReady {
                    qr_url: "https://oapi.dingtalk.com/connect/qrcommit?code=abc".into(),
                    expires_in_secs: 120,
                });
                if cancel.load(Ordering::Acquire) {
                    return Err(QrLoginError::Cancelled);
                }
                on_event(QrLoginEvent::ScannedAwaitingConfirm);
                on_event(QrLoginEvent::ExchangingToken);
                Ok("qr-ok".to_owned())
            });

        let cancel = AtomicBool::new(false);
        let mut events = Vec::new();
        ops.run_qr_login("20260001", &cancel, &mut |ev| events.push(ev))
            .unwrap();
        assert_eq!(events.len(), 3);
        assert!(ops.has_cached_token("20260001"));

        // Student mismatch from QR token is rejected without saving.
        assert_eq!(
            ops.run_qr_login("20260002", &cancel, &mut |_| {})
                .unwrap_err()
                .code,
            DesktopErrorCode::SessionImportRejected
        );
        assert!(!ops.has_cached_token("20260002"));

        // Cancellation, expiry, and network failure map to closed QR codes.
        let cancelled = AtomicBool::new(true);
        assert_eq!(
            ops.run_qr_login("20260001", &cancelled, &mut |_| {})
                .unwrap_err()
                .code,
            DesktopErrorCode::QrLoginCancelled
        );

        let expired_ops = DesktopOperations::new(dir.path().join("expired"))
            .with_qr_authenticator(|_, _| Err(QrLoginError::Expired));
        assert_eq!(
            expired_ops
                .run_qr_login("20260001", &AtomicBool::new(false), &mut |_| {})
                .unwrap_err()
                .code,
            DesktopErrorCode::QrLoginExpired
        );

        let failed_ops = DesktopOperations::new(dir.path().join("failed"))
            .with_qr_authenticator(|_, _| Err(QrLoginError::NetworkError));
        assert_eq!(
            failed_ops
                .run_qr_login("20260001", &AtomicBool::new(false), &mut |_| {})
                .unwrap_err()
                .code,
            DesktopErrorCode::QrLoginFailed
        );
    }
}
