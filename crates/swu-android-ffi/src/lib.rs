//! Android UniFFI native library boundary.

pub mod probe;

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use swu_core::api_models::{DormitoryInfo, JsonId, LeaveRecords, StudentProfile, Transition};
use swu_core::auth::{AuthError, AuthFailureReason};
use swu_core::client::{ClientError, HttpSwuClient, SwuApiClient};
use swu_core::login::{CaptchaProvider, CaptchaProviderError, authenticate_token};
use swu_core::service::{CheckinService, MemoryTokenStore, TokenStore};
use swu_platform::lock::RuntimeLock;

pub use probe::run_environment_probe;
#[cfg(feature = "synthetic-test")]
pub use synthetic::{debug_lock_hold, debug_lock_release, debug_lock_try_once};

uniffi::setup_scaffolding!();

/// Manual image-only captcha callback implemented on the Android UI side.
#[uniffi::export(callback_interface)]
pub trait CaptchaBroker: Send + Sync {
    fn is_cancelled(&self) -> bool;
    fn request(&self, image_bytes: Vec<u8>) -> Option<String>;
}

/// Errors raised when constructing the Android FFI bridge client.
#[derive(Debug, PartialEq, Eq, uniffi::Error)]
#[uniffi(flat_error)]
pub enum BridgeError {
    InvalidLockPath,
    RandomSourceFailed,
}

impl fmt::Display for BridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLockPath => f.write_str("absolute lock path required"),
            Self::RandomSourceFailed => f.write_str("random source unavailable"),
        }
    }
}

impl std::error::Error for BridgeError {}

#[derive(Debug)]
enum OperationError {
    Busy,
    Cancelled,
    Auth(AuthError),
    Failed,
}

type TokenProviderFn = Arc<
    dyn Fn(&str, &str, Duration, &Arc<dyn CaptchaBroker>) -> Result<String, OperationError>
        + Send
        + Sync,
>;
type ClientFactoryFn =
    Arc<dyn Fn(&str, Duration) -> Result<Box<dyn SwuApiClient>, ClientError> + Send + Sync>;

/// Map an `AuthFailureReason` to the fixed snake_case error string shared with Python.
pub fn auth_reason_code(reason: AuthFailureReason) -> &'static str {
    match reason {
        AuthFailureReason::CredentialRejected => "credential_rejected",
        AuthFailureReason::CaptchaFailed => "captcha_failed",
        AuthFailureReason::NetworkError => "network_error",
        AuthFailureReason::LoginPageChanged => "login_page_changed",
        AuthFailureReason::OAuthFlowChanged => "oauth_flow_changed",
        AuthFailureReason::TicketFailed => "ticket_failed",
        AuthFailureReason::TokenExchangeFailed => "token_exchange_failed",
        AuthFailureReason::Unknown => "unknown",
    }
}

fn error_json(code: &str) -> String {
    json!({ "schema_version": 1, "error": code }).to_string()
}

struct BridgeCaptchaProvider {
    broker: Arc<dyn CaptchaBroker>,
}

impl CaptchaProvider for BridgeCaptchaProvider {
    fn solve(&self, image_bytes: &[u8]) -> Result<Option<String>, CaptchaProviderError> {
        if self.broker.is_cancelled() {
            return Err(CaptchaProviderError);
        }
        Ok(self.broker.request(image_bytes.to_vec()))
    }
}

struct GuardedClient {
    inner: Box<dyn SwuApiClient>,
    broker: Arc<dyn CaptchaBroker>,
    allowed_submit: bool,
    cancelled: Arc<AtomicBool>,
}

impl SwuApiClient for GuardedClient {
    fn get_student_profile(&self) -> Result<StudentProfile, ClientError> {
        self.inner.get_student_profile()
    }

    fn get_dormitory_info(&self) -> Result<DormitoryInfo, ClientError> {
        self.inner.get_dormitory_info()
    }

    fn get_transition(&self) -> Result<Option<Transition>, ClientError> {
        self.inner.get_transition()
    }

    fn get_leave_record_set(&self) -> Result<LeaveRecords, ClientError> {
        self.inner.get_leave_record_set()
    }

    fn submit_checkin_form(&self, form_id: &JsonId, payload: &Value) -> Result<Value, ClientError> {
        if !self.allowed_submit || self.broker.is_cancelled() {
            self.cancelled.store(true, Ordering::SeqCst);
            return Err(ClientError::Configuration);
        }
        self.inner.submit_checkin_form(form_id, payload)
    }
}

/// Process-scoped Android manual check-in client backed by `swu-core`.
#[derive(uniffi::Object)]
pub struct AndroidCheckinClient {
    broker: Arc<dyn CaptchaBroker>,
    lock_path: PathBuf,
    tokens: Arc<MemoryTokenStore>,
    salt: [u8; 32],
    fingerprint: Mutex<Option<[u8; 32]>>,
    token_provider: TokenProviderFn,
    client_factory: ClientFactoryFn,
    #[cfg(feature = "synthetic-test")]
    synthetic: Option<Arc<synthetic::SyntheticState>>,
}

#[uniffi::export]
impl AndroidCheckinClient {
    /// Construct a production client using HTTPS transport and an OS runtime lock.
    #[uniffi::constructor]
    pub fn new(
        broker: Box<dyn CaptchaBroker>,
        lock_path: String,
    ) -> Result<Arc<Self>, BridgeError> {
        let lock = validate_lock_path(&lock_path)?;
        let salt = generate_salt()?;
        let token_provider: TokenProviderFn = Arc::new(|username, password, timeout, broker| {
            if broker.is_cancelled() {
                return Err(OperationError::Cancelled);
            }
            let provider = BridgeCaptchaProvider {
                broker: Arc::clone(broker),
            };
            authenticate_token(username, password, timeout, &provider).map_err(OperationError::Auth)
        });
        let client_factory: ClientFactoryFn = Arc::new(|token, timeout| {
            HttpSwuClient::new(token, timeout).map(|c| Box::new(c) as Box<dyn SwuApiClient>)
        });
        Ok(Arc::new(Self {
            broker: Arc::from(broker),
            lock_path: lock,
            tokens: Arc::new(MemoryTokenStore::default()),
            salt,
            fingerprint: Mutex::new(None),
            token_provider,
            client_factory,
            #[cfg(feature = "synthetic-test")]
            synthetic: None,
        }))
    }

    /// Run `probe`, `diagnose`, or explicitly confirmed `checkin` and return fixed-schema JSON.
    pub fn run(
        &self,
        operation: String,
        username: String,
        password: String,
        confirmed: bool,
    ) -> String {
        if !matches!(operation.as_str(), "probe" | "diagnose" | "checkin") {
            return error_json("invalid_operation");
        }
        let trimmed_user = username.trim();
        if trimmed_user.is_empty()
            || password.is_empty()
            || username.len() > 128
            || password.len() > 1024
        {
            return error_json("invalid_credentials");
        }
        if operation == "checkin" && !confirmed {
            return error_json("confirmation_required");
        }
        if self.broker.is_cancelled() {
            return error_json("cancelled");
        }

        let outcome = catch_unwind(AssertUnwindSafe(|| {
            self.run_inner(&operation, trimmed_user, &password, confirmed)
        }));
        match outcome {
            Ok(Ok(payload)) => payload,
            Ok(Err(OperationError::Busy)) => error_json("busy"),
            Ok(Err(OperationError::Cancelled)) => error_json("cancelled"),
            Ok(Err(OperationError::Auth(err))) => error_json(auth_reason_code(err.reason)),
            Ok(Err(OperationError::Failed)) | Err(_) => error_json("operation_failed"),
        }
    }

    /// Clear in-memory tokens and credential fingerprint binding.
    pub fn clear(&self) {
        self.tokens.clear();
        if let Ok(mut fp) = self.fingerprint.lock() {
            *fp = None;
        }
    }
}

impl AndroidCheckinClient {
    fn run_inner(
        &self,
        operation: &str,
        username: &str,
        password: &str,
        confirmed: bool,
    ) -> Result<String, OperationError> {
        let _lock = RuntimeLock::acquire(&self.lock_path)
            .map_err(|_| OperationError::Failed)?
            .ok_or(OperationError::Busy)?;

        let creds_bytes =
            serde_json::to_vec(&(username, password)).map_err(|_| OperationError::Failed)?;
        let mut hasher = Sha256::new();
        hasher.update(self.salt);
        hasher.update(&creds_bytes);
        let next_fp: [u8; 32] = hasher.finalize().into();

        {
            let mut guard = self
                .fingerprint
                .lock()
                .map_err(|_| OperationError::Failed)?;
            if guard.as_ref() != Some(&next_fp) {
                self.tokens.clear();
                *guard = Some(next_fp);
            }
        }

        let allowed_submit = operation == "checkin" && confirmed;
        let cancelled_flag = Arc::new(AtomicBool::new(false));
        let auth_failure_flag: Arc<Mutex<Option<OperationError>>> = Arc::new(Mutex::new(None));

        let broker_for_token = Arc::clone(&self.broker);
        let provider_fn = Arc::clone(&self.token_provider);
        let cancelled_for_token = Arc::clone(&cancelled_flag);
        let auth_err_for_token = Arc::clone(&auth_failure_flag);

        let broker_for_client = Arc::clone(&self.broker);
        let client_factory = Arc::clone(&self.client_factory);
        let cancelled_for_client = Arc::clone(&cancelled_flag);

        let service = CheckinService::new()
            .with_token_store(Arc::clone(&self.tokens) as Arc<dyn TokenStore>)
            .with_diagnostic(|_| {})
            .with_token_provider(move |user, pass, timeout| {
                if broker_for_token.is_cancelled() {
                    cancelled_for_token.store(true, Ordering::SeqCst);
                    return Err(AuthFailureReason::Unknown.into());
                }
                match provider_fn(user, pass, timeout, &broker_for_token) {
                    Ok(token) => Ok(token),
                    Err(OperationError::Cancelled) => {
                        cancelled_for_token.store(true, Ordering::SeqCst);
                        Err(AuthFailureReason::Unknown.into())
                    }
                    Err(OperationError::Auth(auth_err)) => {
                        if let Ok(mut slot) = auth_err_for_token.lock() {
                            *slot = Some(OperationError::Auth(auth_err));
                        }
                        Err(auth_err)
                    }
                    Err(other) => {
                        if let Ok(mut slot) = auth_err_for_token.lock() {
                            *slot = Some(other);
                        }
                        Err(AuthFailureReason::Unknown.into())
                    }
                }
            })
            .with_client_factory(move |token, timeout| {
                let inner = client_factory(token, timeout)?;
                Ok(Box::new(GuardedClient {
                    inner,
                    broker: Arc::clone(&broker_for_client),
                    allowed_submit,
                    cancelled: Arc::clone(&cancelled_for_client),
                }))
            });

        let result = match operation {
            "diagnose" => {
                let report = service.diagnose(username, password, true, true);
                json!({
                    "schema_version": 1,
                    "mode": "diagnose",
                    "checks": {
                        "authentication": report.authentication,
                        "leave_policy": report.leave_policy,
                        "student_profile": report.student_profile,
                        "dormitory_schema": report.dormitory_schema,
                        "checkin_api": report.checkin_api,
                    }
                })
                .to_string()
            }
            "probe" => service.run_probe(username, password).to_json_compact(),
            "checkin" => service
                .run_checkin(username, password, 1, 0)
                .to_json_compact(),
            _ => return Err(OperationError::Failed),
        };

        #[cfg(feature = "synthetic-test")]
        if let Some(synth) = &self.synthetic
            && synth
                .unexpected_failure_triggered
                .swap(false, Ordering::SeqCst)
        {
            return Err(OperationError::Failed);
        }

        if cancelled_flag.load(Ordering::SeqCst) || self.broker.is_cancelled() {
            return Err(OperationError::Cancelled);
        }
        if let Ok(mut slot) = auth_failure_flag.lock()
            && let Some(err) = slot.take()
        {
            return match err {
                OperationError::Failed => Err(OperationError::Failed),
                OperationError::Cancelled => Err(OperationError::Cancelled),
                OperationError::Busy => Err(OperationError::Busy),
                OperationError::Auth(_) => Ok(result),
            };
        }

        Ok(result)
    }

    /// Construct a client with custom providers (for Rust contract tests).
    #[doc(hidden)]
    pub fn with_providers_for_test(
        broker: Box<dyn CaptchaBroker>,
        lock_path: String,
        token_provider: impl Fn(
            &str,
            &str,
            Duration,
            &Arc<dyn CaptchaBroker>,
        ) -> Result<String, AuthError>
        + Send
        + Sync
        + 'static,
        client_factory: impl Fn(&str, Duration) -> Result<Box<dyn SwuApiClient>, ClientError>
        + Send
        + Sync
        + 'static,
    ) -> Result<Arc<Self>, BridgeError> {
        let lock = validate_lock_path(&lock_path)?;
        let salt = generate_salt()?;
        Ok(Arc::new(Self {
            broker: Arc::from(broker),
            lock_path: lock,
            tokens: Arc::new(MemoryTokenStore::default()),
            salt,
            fingerprint: Mutex::new(None),
            token_provider: Arc::new(move |u, p, t, b| {
                token_provider(u, p, t, b).map_err(OperationError::Auth)
            }),
            client_factory: Arc::new(client_factory),
            #[cfg(feature = "synthetic-test")]
            synthetic: None,
        }))
    }
}

fn validate_lock_path(lock_path: &str) -> Result<PathBuf, BridgeError> {
    let path = Path::new(lock_path);
    if lock_path.trim().is_empty() || !path.is_absolute() || path.parent().is_none() {
        return Err(BridgeError::InvalidLockPath);
    }
    Ok(path.to_path_buf())
}

fn generate_salt() -> Result<[u8; 32], BridgeError> {
    let mut salt = [0u8; 32];
    getrandom::fill(&mut salt).map_err(|_| BridgeError::RandomSourceFailed)?;
    Ok(salt)
}

#[cfg(feature = "synthetic-test")]
mod synthetic {
    use super::*;
    use std::sync::atomic::AtomicU32;
    use swu_core::login::{
        AuthHttpRequest, AuthHttpResponse, AuthHttpSession, AuthSessionError,
        authenticate_token_with_session,
    };

    pub const SYNTHETIC_USER: &str = "synthetic-user";
    pub const SYNTHETIC_SECRET: &str = "synthetic-password";

    // Valid 2x2 RGBA PNG used to exercise the byte-array boundary and Android BitmapFactory.
    const SYNTHETIC_IMAGE: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 2, 8, 6,
        0, 0, 0, 114, 182, 13, 36, 0, 0, 0, 14, 73, 68, 65, 84, 120, 156, 99, 248, 15, 5, 12, 48,
        6, 0, 143, 130, 15, 241, 60, 165, 86, 81, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];

    static DEBUG_HELD_LOCK: Mutex<Option<RuntimeLock>> = Mutex::new(None);

    pub(super) struct SyntheticState {
        pub(super) submissions: AtomicU32,
        pub(super) checked: AtomicBool,
        pub(super) student: Mutex<String>,
        pub(super) state: Mutex<String>,
        pub(super) fail_unexpected: AtomicBool,
        pub(super) unexpected_failure_triggered: AtomicBool,
    }

    impl SyntheticState {
        fn new() -> Self {
            Self {
                submissions: AtomicU32::new(0),
                checked: AtomicBool::new(false),
                student: Mutex::new(SYNTHETIC_USER.to_owned()),
                state: Mutex::new("pending".to_owned()),
                fail_unexpected: AtomicBool::new(false),
                unexpected_failure_triggered: AtomicBool::new(false),
            }
        }
    }

    struct SyntheticAuthSession {
        discovery: Vec<AuthHttpResponse>,
        cursor: usize,
    }

    impl SyntheticAuthSession {
        fn new() -> Self {
            let fixtures: Value = serde_json::from_str(include_str!(
                "../../../tests/contract/golden/oauth_fixtures.json"
            ))
            .expect("bundled oauth fixtures must be valid JSON");
            let discovery = fixtures["discovery"]["responses"]
                .as_array()
                .expect("discovery responses must be an array")
                .iter()
                .map(|row| AuthHttpResponse {
                    url: row["response_url"].as_str().unwrap().to_owned(),
                    status: row["status"].as_u64().unwrap() as u16,
                    location: row["location"].as_str().map(str::to_owned),
                    body: row["html"].as_str().unwrap().as_bytes().to_vec(),
                })
                .collect();
            Self {
                discovery,
                cursor: 0,
            }
        }
    }

    impl AuthHttpSession for SyntheticAuthSession {
        fn execute(
            &mut self,
            request: AuthHttpRequest,
        ) -> Result<AuthHttpResponse, AuthSessionError> {
            if self.cursor < self.discovery.len() {
                let resp = self.discovery[self.cursor].clone();
                self.cursor += 1;
                return Ok(resp);
            }
            if request.method == "GET" && request.url == "https://idm.swu.edu.cn/am/validate.code" {
                return Ok(AuthHttpResponse {
                    url: request.url,
                    status: 200,
                    location: None,
                    body: SYNTHETIC_IMAGE.to_vec(),
                });
            }
            if request.method == "POST" && request.url == "https://idm.swu.edu.cn/am/UI/Login" {
                let code = request
                    .form
                    .as_ref()
                    .and_then(|f| f.get("validateCode"))
                    .map(String::as_str);
                if code == Some("Ab12") {
                    return Ok(AuthHttpResponse {
                        url: "https://uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize?ticket=synthetic-identity"
                            .to_owned(),
                        status: 412,
                        location: None,
                        body: Vec::new(),
                    });
                }
                return Ok(AuthHttpResponse {
                    url: request.url,
                    status: 200,
                    location: None,
                    body: "验证码错误".as_bytes().to_vec(),
                });
            }
            if request.method == "GET"
                && request
                    .url
                    .starts_with("https://of.swu.edu.cn/cas/oauth/callback/SWU_CAS2_FEDERAL?")
            {
                return Ok(AuthHttpResponse {
                    url: "https://of.swu.edu.cn/&ticket=synthetic-token-ticket".to_owned(),
                    status: 404,
                    location: None,
                    body: Vec::new(),
                });
            }
            if request.method == "GET"
                && request.url.starts_with(
                    "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/exchange-token?",
                )
            {
                return Ok(AuthHttpResponse {
                    url: request.url,
                    status: 200,
                    location: None,
                    body: br#"{"data":"synthetic-token"}"#.to_vec(),
                });
            }
            Err(AuthSessionError::Network)
        }
    }

    struct SyntheticApiClient {
        state: Arc<SyntheticState>,
    }

    impl SwuApiClient for SyntheticApiClient {
        fn get_student_profile(&self) -> Result<StudentProfile, ClientError> {
            if self.state.fail_unexpected.load(Ordering::SeqCst) {
                self.state
                    .unexpected_failure_triggered
                    .store(true, Ordering::SeqCst);
                return Err(ClientError::Schema);
            }
            let student_id = self
                .state
                .student
                .lock()
                .map_err(|_| ClientError::Schema)?
                .clone();
            Ok(StudentProfile { student_id })
        }

        fn get_dormitory_info(&self) -> Result<DormitoryInfo, ClientError> {
            Ok(DormitoryInfo {
                latitude: 29.8,
                longitude: 106.4,
                building: "synthetic-building".to_owned(),
                room: "synthetic-room".to_owned(),
            })
        }

        fn get_transition(&self) -> Result<Option<Transition>, ClientError> {
            let mode = self
                .state
                .state
                .lock()
                .map_err(|_| ClientError::Schema)?
                .clone();
            if mode == "no_task" {
                return Ok(None);
            }
            let status = if self.state.checked.load(Ordering::SeqCst) {
                "已签到"
            } else {
                "未签到"
            };
            Ok(Some(Transition {
                record_id: Some(JsonId::Str("synthetic-record".to_owned())),
                form_id: Some(JsonId::Str("synthetic-form".to_owned())),
                checkin_status: status.to_owned(),
            }))
        }

        fn get_leave_record_set(&self) -> Result<LeaveRecords, ClientError> {
            Ok(LeaveRecords::default())
        }

        fn submit_checkin_form(
            &self,
            _form_id: &JsonId,
            _payload: &Value,
        ) -> Result<Value, ClientError> {
            self.state.submissions.fetch_add(1, Ordering::SeqCst);
            self.state.checked.store(true, Ordering::SeqCst);
            Ok(json!({"code": "200", "success": true}))
        }
    }

    #[uniffi::export]
    impl AndroidCheckinClient {
        /// Construct a synthetic-transport client for instrumentation and FFI contract tests.
        #[uniffi::constructor]
        pub fn new_synthetic(
            broker: Box<dyn CaptchaBroker>,
            lock_path: String,
        ) -> Result<Arc<Self>, BridgeError> {
            let lock = validate_lock_path(&lock_path)?;
            let salt = generate_salt()?;
            let synth = Arc::new(SyntheticState::new());
            let synth_for_client = Arc::clone(&synth);

            let token_provider: TokenProviderFn =
                Arc::new(|username, password, _timeout, broker| {
                    if broker.is_cancelled() {
                        return Err(OperationError::Cancelled);
                    }
                    if username != SYNTHETIC_USER || password != SYNTHETIC_SECRET {
                        return Err(OperationError::Failed);
                    }
                    let mut session = SyntheticAuthSession::new();
                    let provider = BridgeCaptchaProvider {
                        broker: Arc::clone(broker),
                    };
                    authenticate_token_with_session(
                        &mut session,
                        username,
                        password,
                        &provider,
                        1,
                        |_| {},
                    )
                    .map_err(OperationError::Auth)
                });

            let client_factory: ClientFactoryFn = Arc::new(move |_token, _timeout| {
                Ok(Box::new(SyntheticApiClient {
                    state: Arc::clone(&synth_for_client),
                }))
            });

            Ok(Arc::new(Self {
                broker: Arc::from(broker),
                lock_path: lock,
                tokens: Arc::new(MemoryTokenStore::default()),
                salt,
                fingerprint: Mutex::new(None),
                token_provider,
                client_factory,
                synthetic: Some(synth),
            }))
        }

        /// Return the count of synthetic form submissions executed by this client.
        pub fn synthetic_submissions(&self) -> u32 {
            self.synthetic
                .as_ref()
                .map_or(0, |s| s.submissions.load(Ordering::SeqCst))
        }

        /// Set synthetic transition state (`"pending"` or `"no_task"`).
        pub fn synthetic_set_state(&self, state: String) {
            if let Some(synth) = &self.synthetic
                && let Ok(mut guard) = synth.state.lock()
            {
                *guard = state;
            }
        }

        /// Override the synthetic profile student ID returned by the mock API.
        pub fn synthetic_set_student(&self, student_id: String) {
            if let Some(synth) = &self.synthetic
                && let Ok(mut guard) = synth.student.lock()
            {
                *guard = student_id;
            }
        }

        /// Simulate an unexpected internal backend error without leaking details.
        pub fn synthetic_set_unexpected_failure(&self, fail: bool) {
            if let Some(synth) = &self.synthetic {
                synth.fail_unexpected.store(fail, Ordering::SeqCst);
            }
        }

        /// Report whether an in-memory token is currently cached for `username`.
        pub fn synthetic_has_cached_token(&self, username: String) -> bool {
            self.tokens.get(&username).ok().flatten().is_some()
        }
    }

    /// Attempt a non-blocking runtime lock once and release immediately.
    #[uniffi::export]
    pub fn debug_lock_try_once(lock_path: String) -> bool {
        matches!(RuntimeLock::acquire(Path::new(&lock_path)), Ok(Some(_)))
    }

    /// Acquire and retain a process-scoped debug runtime lock until released or process exit.
    #[uniffi::export]
    pub fn debug_lock_hold(lock_path: String) -> bool {
        let Ok(mut guard) = DEBUG_HELD_LOCK.lock() else {
            return false;
        };
        if guard.is_some() {
            return false;
        }
        match RuntimeLock::acquire(Path::new(&lock_path)) {
            Ok(Some(lock)) => {
                *guard = Some(lock);
                true
            }
            _ => false,
        }
    }

    /// Release any held debug runtime lock.
    #[uniffi::export]
    pub fn debug_lock_release() {
        if let Ok(mut guard) = DEBUG_HELD_LOCK.lock() {
            *guard = None;
        }
    }
}
