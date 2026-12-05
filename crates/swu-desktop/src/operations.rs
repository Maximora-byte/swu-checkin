//! Shared desktop service adapter; no platform-specific storage or scheduling.

use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use swu_core::login::CaptchaProvider;
use swu_core::models::{CheckinResult, RunMode};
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

pub struct DesktopOperations {
    root: PathBuf,
    token_store: Arc<dyn TokenStore>,
    captcha_provider: Option<Arc<dyn CaptchaProvider>>,
    service_customizer: Option<ServiceCustomizer>,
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

    fn bound_session(&self, username: &str) -> Option<CachedToken> {
        if username.is_empty() {
            return None;
        }
        self.token_store
            .get(username)
            .ok()
            .flatten()
            .filter(|record| record.student_id == username && !record.token.is_empty())
    }

    pub fn has_cached_token(&self, username: &str) -> bool {
        self.bound_session(username).is_some()
    }

    pub fn import_auth_token(&self, username: &str, token: &str) -> Result<(), DesktopError> {
        self.build_service()
            .import_auth_token(username, token)
            .map(|_| ())
            .map_err(|err| {
                DesktopError::new(match err {
                    ImportTokenError::Auth(_) => DesktopErrorCode::SessionImportRejected,
                    ImportTokenError::Store(_) => DesktopErrorCode::SessionStoreFailed,
                })
            })
    }

    fn readonly_service(&self, username: &str, password: &str) -> Option<CheckinService> {
        if password.is_empty() {
            let record = self.bound_session(username)?;
            Some(self.build_service().with_auth_token(Some(record.token)))
        } else {
            Some(self.build_service())
        }
    }

    pub fn diagnose(&self, username: &str, password: &str) -> bool {
        let Some(service) = self.readonly_service(username, password) else {
            return false;
        };
        let report = service.diagnose(username, password, false, false);
        report.authentication
            && report.leave_policy
            && report.student_profile
            && report.dormitory_schema
            && report.checkin_api
    }

    pub fn probe(&self, username: &str, password: &str) -> CheckinResult {
        match self.readonly_service(username, password) {
            Some(service) => service.run_probe(username, password),
            None => CheckinResult::from_status(CheckinStatus::LoginFailed, 1, 0, RunMode::Probe)
                .expect("login failure is a valid probe result"),
        }
    }

    pub fn check_in(
        &self,
        username: &str,
        password: &str,
    ) -> Result<CheckinResult, OperationError> {
        if self.is_probe_only() {
            return Err(OperationError::Desktop(DesktopError::new(
                DesktopErrorCode::ReadonlyEnabled,
            )));
        }
        if password.is_empty() {
            return Err(DesktopErrorCode::CredentialsEmpty.into());
        }

        let lock_path = match &self.lock_path {
            Some(path) => path.clone(),
            None => default_lock_path().map_err(|_| OperationError::LockUnavailable)?,
        };
        let _guard = RuntimeLock::acquire(&lock_path)
            .map_err(|_| OperationError::LockUnavailable)?
            .ok_or(OperationError::LockBusy)?;

        let result = self.build_service().run_checkin(
            username,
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
    use swu_core::api_models::{DormitoryInfo, JsonId, LeaveRecords, StudentProfile, Transition};
    use swu_core::client::{ClientError, SwuApiClient};
    use swu_core::service::MemoryTokenStore;
    use swu_ocr::{OcrConfig, OcrEngine, OcrError};

    struct ReadOnlyFixture;
    impl SwuApiClient for ReadOnlyFixture {
        fn get_student_profile(&self) -> Result<StudentProfile, ClientError> {
            Ok(StudentProfile {
                student_id: "fixture-user".into(),
            })
        }
        fn get_leave_record_set(&self) -> Result<LeaveRecords, ClientError> {
            Ok(LeaveRecords::default())
        }
        fn get_transition(&self) -> Result<Option<Transition>, ClientError> {
            Ok(None)
        }
        fn get_dormitory_info(&self) -> Result<DormitoryInfo, ClientError> {
            Ok(DormitoryInfo {
                building: "fixture".into(),
                room: "fixture".into(),
                latitude: 0.,
                longitude: 0.,
            })
        }
        fn submit_checkin_form(&self, _: &JsonId, _: &Value) -> Result<Value, ClientError> {
            panic!("read-only fixture received a write")
        }
    }

    #[cfg(windows)]
    #[test]
    fn imported_windows_session_survives_reopen_without_plaintext_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let ops = DesktopOperations::new(dir.path()).with_service_customizer(|s| {
            s.with_client_factory(|_, _| Ok(Box::new(ReadOnlyFixture)))
        });
        ops.import_auth_token("fixture-user", "fixture-session-secret")
            .unwrap();
        drop(ops);
        let bytes = std::fs::read(dir.path().join("auth-token-cache")).unwrap();
        assert!(
            !bytes
                .windows(b"fixture-session-secret".len())
                .any(|w| w == b"fixture-session-secret")
        );
        let reopened = DesktopOperations::new(dir.path());
        assert!(reopened.has_cached_token("fixture-user"));
        assert!(!reopened.has_cached_token("different-user"));
    }

    #[test]
    fn imported_session_is_bound_and_passwordless_only_for_reads() {
        let dir = tempfile::tempdir().unwrap();
        let memory = Arc::new(MemoryTokenStore::default());
        let ops = DesktopOperations::new(dir.path())
            .with_token_store(memory.clone())
            .with_probe_only(false)
            .with_lock_path(dir.path().join("never-acquired.lock"))
            .with_service_customizer(|s| {
                s.with_token_provider(|_, _, _| {
                    panic!("passwordless request invoked password authentication")
                })
                .with_client_factory(|token, _| {
                    if token == "fixture-session" {
                        Ok(Box::new(ReadOnlyFixture))
                    } else {
                        Err(ClientError::SessionExpired)
                    }
                })
            });
        assert!(!ops.has_cached_token("fixture-user"));
        assert_eq!(
            ops.import_auth_token("other-user", "fixture-session")
                .unwrap_err()
                .code,
            DesktopErrorCode::SessionImportRejected
        );
        assert!(!ops.has_cached_token("other-user"));
        ops.import_auth_token("fixture-user", "fixture-session")
            .unwrap();
        assert!(ops.has_cached_token("fixture-user"));
        assert!(
            ops.import_auth_token("fixture-user", "expired-session")
                .is_err()
        );
        assert!(ops.diagnose("fixture-user", ""));
        assert_eq!(
            ops.probe("fixture-user", "").code,
            CheckinStatus::NoTask.code()
        );
        assert!(ops.check_in("fixture-user", "").is_err());
        assert!(!dir.path().join("never-acquired.lock").exists());
        memory
            .save("fixture-user", "expired-session", "fixture-user")
            .unwrap();
        assert!(!ops.diagnose("fixture-user", ""));
        assert_ne!(
            ops.probe("fixture-user", "").code,
            CheckinStatus::NoTask.code()
        );
        memory
            .save("other-user", "fixture-session", "fixture-user")
            .unwrap();
        assert!(!ops.has_cached_token("other-user"));
        assert!(!ops.diagnose("other-user", ""));
        assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
    }

    #[test]
    fn verified_session_reports_local_storage_failure_separately() {
        let dir = tempfile::tempdir().unwrap();
        let invalid_root = dir.path().join("ordinary-file");
        std::fs::write(&invalid_root, b"unchanged").unwrap();
        let ops = DesktopOperations::new(&invalid_root).with_service_customizer(|s| {
            s.with_client_factory(|_, _| Ok(Box::new(ReadOnlyFixture)))
        });
        let error = ops
            .import_auth_token("fixture-user", "fixture-session")
            .unwrap_err();
        assert_eq!(error.code, DesktopErrorCode::SessionStoreFailed);
        assert!(!format!("{error:?} {error}").contains("fixture"));
        assert_eq!(std::fs::read(invalid_root).unwrap(), b"unchanged");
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
}
