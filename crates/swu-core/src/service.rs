//! Check-in policy, orchestration, retry, token caching, and result construction.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, FixedOffset};
use serde_json::{Value, json};

pub use crate::api_models::business_response_succeeded;
use crate::api_models::{CheckinSubmission, StudentProfile, Transition};
use crate::auth::{AuthError, AuthFailureReason, auth_failure_status};
use crate::client::{ClientError, HttpSwuClient, SwuApiClient};
use crate::login::{CaptchaProvider, authenticate_token};
use crate::models::{CheckinResult, RunMode};
use crate::qr_login::authenticate_with_cas_cookie;
use crate::status::{CheckinStatus, VacationStatus};
use crate::time_utils::now_shanghai;

pub const DEFAULT_MAX_ATTEMPTS: u32 = 3;
pub const DEFAULT_RETRY_DELAY_SECS: u64 = 8;

const CONFIRM_DELAYS_MS: [u64; 4] = [0, 300, 600, 1000];
const MAX_AUTH_TOKEN_LEN: usize = 512;

/// A token bound to the student identity validated before caching.
#[derive(Clone, Eq, PartialEq)]
pub struct CachedToken {
    pub token: String,
    pub student_id: String,
}

impl fmt::Debug for CachedToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CachedToken").finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TokenStoreError;

impl fmt::Display for TokenStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("认证令牌缓存不可用或格式无效")
    }
}

impl std::error::Error for TokenStoreError {}

pub trait TokenStore: Send + Sync {
    fn get(&self, username: &str) -> Result<Option<CachedToken>, TokenStoreError>;
    fn save(&self, username: &str, token: &str, student_id: &str) -> Result<(), TokenStoreError>;
    fn delete(&self, username: &str) -> Result<(), TokenStoreError>;
}

/// Process-local in-memory token store (used by Android, macOS preview, and tests).
#[derive(Default)]
pub struct MemoryTokenStore {
    entries: Mutex<HashMap<String, CachedToken>>,
}

impl fmt::Debug for MemoryTokenStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryTokenStore").finish_non_exhaustive()
    }
}

impl MemoryTokenStore {
    pub fn clear(&self) {
        if let Ok(mut guard) = self.entries.lock() {
            guard.clear();
        }
    }
}

impl TokenStore for MemoryTokenStore {
    fn get(&self, username: &str) -> Result<Option<CachedToken>, TokenStoreError> {
        let guard = self.entries.lock().map_err(|_| TokenStoreError)?;
        Ok(guard.get(username).cloned())
    }

    fn save(&self, username: &str, token: &str, student_id: &str) -> Result<(), TokenStoreError> {
        let mut guard = self.entries.lock().map_err(|_| TokenStoreError)?;
        guard.insert(
            username.to_owned(),
            CachedToken {
                token: token.to_owned(),
                student_id: student_id.to_owned(),
            },
        );
        Ok(())
    }

    fn delete(&self, username: &str) -> Result<(), TokenStoreError> {
        let mut guard = self.entries.lock().map_err(|_| TokenStoreError)?;
        guard.remove(username);
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DoctorReport {
    pub authentication: bool,
    pub leave_policy: bool,
    pub student_profile: bool,
    pub dormitory_schema: bool,
    pub checkin_api: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImportTokenError {
    Auth(AuthError),
    Store(TokenStoreError),
}

impl fmt::Display for ImportTokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auth(err) => err.fmt(f),
            Self::Store(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for ImportTokenError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FailureStage {
    Auth,
    TokenValidation,
    Leave,
    Transition,
    Dormitory,
    Submit,
    Confirm,
}

impl FailureStage {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Auth => "auth",
            Self::TokenValidation => "token_validation",
            Self::Leave => "leave",
            Self::Transition => "transition",
            Self::Dormitory => "dormitory",
            Self::Submit => "submit",
            Self::Confirm => "confirm",
        }
    }
}

struct StageFailure {
    stage: FailureStage,
    category: String,
    status: CheckinStatus,
    retryable: bool,
}

struct StagedAuthError {
    reason: AuthFailureReason,
    stage: FailureStage,
    category: String,
    retryable: bool,
}

enum PreSubmitError {
    Auth(StagedAuthError),
    Stage(StageFailure),
}

enum ReadError {
    SessionExpired(FailureStage),
    Stage(StageFailure),
}

enum ValidateTokenError {
    Invalid,
    Staged(StagedAuthError),
}

struct AttemptOutcome {
    status: CheckinStatus,
    retryable: bool,
}

struct AuthenticatedSession {
    client: Box<dyn SwuApiClient>,
    student: StudentProfile,
    from_cache: bool,
    from_supplied_token: bool,
}

enum PreSubmitReady {
    Early(CheckinStatus),
    Ready {
        client: Box<dyn SwuApiClient>,
        submission: CheckinSubmission,
    },
}

fn token_validation_error() -> StagedAuthError {
    StagedAuthError {
        reason: AuthFailureReason::TokenExchangeFailed,
        stage: FailureStage::TokenValidation,
        category: "认证令牌校验异常".to_owned(),
        retryable: false,
    }
}

fn normalize_auth_token(token: Option<&str>) -> Result<Option<&str>, StagedAuthError> {
    let Some(raw) = token else {
        return Ok(None);
    };
    if raw.is_empty()
        || raw != raw.trim()
        || raw.len() > MAX_AUTH_TOKEN_LEN
        || !raw.is_ascii()
        || raw.bytes().any(|b| b <= 32 || b == 127)
    {
        return Err(token_validation_error());
    }
    Ok(Some(raw))
}

fn auth_failure_diagnostic(reason: AuthFailureReason) -> &'static str {
    match reason {
        AuthFailureReason::CredentialRejected => "账号凭据未通过认证",
        AuthFailureReason::CaptchaFailed => "验证码校验失败",
        AuthFailureReason::NetworkError => "认证网络异常",
        AuthFailureReason::LoginPageChanged => "登录页面结构异常",
        AuthFailureReason::OAuthFlowChanged => "认证流程结构异常",
        AuthFailureReason::TicketFailed => "认证票据异常",
        AuthFailureReason::TokenExchangeFailed => "认证令牌校验异常",
        AuthFailureReason::Unknown => "认证异常",
    }
}

fn is_explicit_failure(value: &Value) -> bool {
    match value {
        Value::Bool(false) => true,
        Value::Number(n) => n.as_f64() == Some(0.0),
        Value::String(s) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "false" | "0" | "fail" | "failed" | "error"
        ),
        _ => false,
    }
}

/// Classify a submit response without ever logging its body, message, or raw business code.
fn business_response_diagnostic(payload: &Value) -> &'static str {
    if !payload.is_object() {
        return "响应结构异常";
    }
    fn signal<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Value> {
        let nested = value.get("data").filter(|v| v.is_object());
        for obj in [Some(value), nested].into_iter().flatten() {
            for key in keys {
                if let Some(found) = obj.get(*key)
                    && !found.is_null()
                {
                    return Some(found);
                }
            }
        }
        None
    }
    if signal(payload, &["code", "status"]).is_some() {
        return "业务码已返回";
    }
    if signal(payload, &["success", "result", "ok"]).is_some_and(is_explicit_failure) {
        return "显式失败标志";
    }
    "缺少明确业务码或成功标志"
}

/// Build the SWU check-in submission payload from validated API models.
pub fn build_checkin_payload(submission: &CheckinSubmission, today: &str, epoch_ms: i64) -> Value {
    json!({
        "id": submission.transition.record_id,
        "formId": submission.transition.form_id,
        "tsrq": today,
        "xh": submission.student.student_id,
        "qdsj": ["21:00", "23:30"],
        "qsqddd": submission.dormitory.building,
        "qdbj": submission.dormitory.room,
        "qddz": {
            "latitude": submission.dormitory.latitude,
            "longitude": submission.dormitory.longitude,
            "address": submission.dormitory.building,
            "netType": "wifi",
            "operatorType": "unknown",
            "imei": "imei",
            "time": epoch_ms,
            "provider": "lbs",
            "isFromMock": false,
            "isGpsEnabled": true,
            "isWifiEnabled": true,
            "isMobileEnabled": false,
            "isOffset": true,
            "cityAdCode": "023",
            "districtAdCode": "500109",
            "isArea": true,
            "tip": "当前在签到范围内",
        }
    })
}

type TokenProviderFn = Arc<dyn Fn(&str, &str, Duration) -> Result<String, AuthError> + Send + Sync>;
pub type CookieAuthenticator =
    Arc<dyn Fn(&str, Duration) -> Result<String, AuthError> + Send + Sync>;
type ClientFactoryFn =
    Arc<dyn Fn(&str, Duration) -> Result<Box<dyn SwuApiClient>, ClientError> + Send + Sync>;
type SleepFn = Arc<dyn Fn(Duration) + Send + Sync>;
type ClockFn = Arc<dyn Fn() -> Duration + Send + Sync>;
type NowShanghaiFn = Arc<dyn Fn() -> DateTime<FixedOffset> + Send + Sync>;
type RetryJitterFn = Arc<dyn Fn(Duration) -> Duration + Send + Sync>;
type DiagnosticFn = Arc<dyn Fn(&str) + Send + Sync>;

pub struct CheckinService {
    timeout: Duration,
    token_provider: TokenProviderFn,
    cookie_authenticator: CookieAuthenticator,
    client_factory: ClientFactoryFn,
    token_store: Arc<dyn TokenStore>,
    sleep: SleepFn,
    clock: ClockFn,
    now_shanghai: NowShanghaiFn,
    retry_jitter: RetryJitterFn,
    diagnostic: DiagnosticFn,
    auth_token: Option<String>,
}

impl Default for CheckinService {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for CheckinService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CheckinService")
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl CheckinService {
    pub fn new() -> Self {
        let origin = Instant::now();
        Self {
            timeout: Duration::from_secs(10),
            token_provider: Arc::new(|_, _, _| {
                Err(AuthError::from(AuthFailureReason::CaptchaFailed))
            }),
            cookie_authenticator: Arc::new(authenticate_with_cas_cookie),
            client_factory: Arc::new(|token, timeout| {
                HttpSwuClient::new(token, timeout).map(|c| Box::new(c) as Box<dyn SwuApiClient>)
            }),
            token_store: Arc::new(MemoryTokenStore::default()),
            sleep: Arc::new(std::thread::sleep),
            clock: Arc::new(move || origin.elapsed()),
            now_shanghai: Arc::new(now_shanghai),
            retry_jitter: Arc::new(|_| Duration::ZERO),
            diagnostic: Arc::new(|_| {}),
            auth_token: None,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_captcha_provider(mut self, provider: Arc<dyn CaptchaProvider>) -> Self {
        self.token_provider = Arc::new(move |username, password, timeout| {
            authenticate_token(username, password, timeout, provider.as_ref())
        });
        self
    }

    pub fn with_token_provider(
        mut self,
        provider: impl Fn(&str, &str, Duration) -> Result<String, AuthError> + Send + Sync + 'static,
    ) -> Self {
        self.token_provider = Arc::new(provider);
        self
    }

    pub fn with_cookie_authenticator(
        mut self,
        authenticator: impl Fn(&str, Duration) -> Result<String, AuthError> + Send + Sync + 'static,
    ) -> Self {
        self.cookie_authenticator = Arc::new(authenticator);
        self
    }

    pub fn with_client_factory(
        mut self,
        factory: impl Fn(&str, Duration) -> Result<Box<dyn SwuApiClient>, ClientError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.client_factory = Arc::new(factory);
        self
    }

    pub fn with_token_store(mut self, store: Arc<dyn TokenStore>) -> Self {
        self.token_store = store;
        self
    }

    pub fn with_sleep(mut self, sleep: impl Fn(Duration) + Send + Sync + 'static) -> Self {
        self.sleep = Arc::new(sleep);
        self
    }

    pub fn with_clock(mut self, clock: impl Fn() -> Duration + Send + Sync + 'static) -> Self {
        self.clock = Arc::new(clock);
        self
    }

    pub fn with_now_shanghai(
        mut self,
        now_fn: impl Fn() -> DateTime<FixedOffset> + Send + Sync + 'static,
    ) -> Self {
        self.now_shanghai = Arc::new(now_fn);
        self
    }

    pub fn with_retry_jitter(
        mut self,
        jitter: impl Fn(Duration) -> Duration + Send + Sync + 'static,
    ) -> Self {
        self.retry_jitter = Arc::new(jitter);
        self
    }

    pub fn with_diagnostic(mut self, diagnostic: impl Fn(&str) + Send + Sync + 'static) -> Self {
        self.diagnostic = Arc::new(diagnostic);
        self
    }

    pub fn with_auth_token(mut self, auth_token: Option<String>) -> Self {
        self.auth_token = auth_token;
        self
    }

    fn emit(&self, message: &str) {
        (self.diagnostic)(message);
    }

    fn delete_cached_token(&self, username: &str) {
        let _ = self.token_store.delete(username);
    }

    fn staged_auth_error(error: AuthError) -> StagedAuthError {
        StagedAuthError {
            reason: error.reason,
            stage: FailureStage::Auth,
            category: auth_failure_diagnostic(error.reason).to_owned(),
            retryable: error.reason == AuthFailureReason::NetworkError,
        }
    }

    fn status_outcome(status: CheckinStatus) -> AttemptOutcome {
        AttemptOutcome {
            status,
            retryable: status == CheckinStatus::NoTask,
        }
    }

    fn run_stage<T>(
        stage: FailureStage,
        action: impl FnOnce() -> Result<T, ClientError>,
    ) -> Result<T, ReadError> {
        match action() {
            Ok(v) => Ok(v),
            Err(ClientError::SessionExpired) => Err(ReadError::SessionExpired(stage)),
            Err(err) => Err(ReadError::Stage(StageFailure {
                stage,
                category: err.diagnostic_category(),
                status: CheckinStatus::DataError,
                retryable: err.is_transient(),
            })),
        }
    }

    fn diagnose_stage_failure(&self, failure: &StageFailure, prefix: &str) {
        self.emit(&format!(
            "{prefix}（stage={}，{}）",
            failure.stage.as_str(),
            failure.category
        ));
    }

    fn validate_token(
        &self,
        token: &str,
    ) -> Result<(Box<dyn SwuApiClient>, StudentProfile), ValidateTokenError> {
        let client = (self.client_factory)(token, self.timeout).map_err(|err| {
            ValidateTokenError::Staged(StagedAuthError {
                reason: AuthFailureReason::TokenExchangeFailed,
                stage: FailureStage::TokenValidation,
                category: err.diagnostic_category(),
                retryable: false,
            })
        })?;
        match client.get_student_profile() {
            Ok(profile) => Ok((client, profile)),
            Err(ClientError::SessionExpired) | Err(ClientError::HttpStatus(401 | 403)) => {
                Err(ValidateTokenError::Invalid)
            }
            Err(err) if err.is_request_error() => {
                let transient = err.is_transient();
                Err(ValidateTokenError::Staged(StagedAuthError {
                    reason: if transient {
                        AuthFailureReason::NetworkError
                    } else {
                        AuthFailureReason::TokenExchangeFailed
                    },
                    stage: FailureStage::TokenValidation,
                    category: err.diagnostic_category(),
                    retryable: transient,
                }))
            }
            Err(err) => Err(ValidateTokenError::Staged(StagedAuthError {
                reason: AuthFailureReason::TokenExchangeFailed,
                stage: FailureStage::TokenValidation,
                category: err.diagnostic_category(),
                retryable: false,
            })),
        }
    }

    fn authenticated_session(
        &self,
        username: &str,
        password: &str,
        read_token_cache: bool,
        write_token_cache: bool,
        use_supplied_token: bool,
    ) -> Result<AuthenticatedSession, StagedAuthError> {
        if use_supplied_token
            && let Some(supplied) = normalize_auth_token(self.auth_token.as_deref())?
        {
            match self.validate_token(supplied) {
                Ok((client, student)) => {
                    if student.student_id != username {
                        return Err(token_validation_error());
                    }
                    return Ok(AuthenticatedSession {
                        client,
                        student,
                        from_cache: false,
                        from_supplied_token: true,
                    });
                }
                Err(ValidateTokenError::Invalid) => {
                    if !password.is_empty() {
                        self.emit("预置认证令牌已失效，回退至账号密码认证");
                    } else {
                        return Err(token_validation_error());
                    }
                }
                Err(ValidateTokenError::Staged(err)) => return Err(err),
            }
        }

        let cached = if read_token_cache {
            self.token_store.get(username).ok().flatten()
        } else {
            None
        };
        if let Some(cached) = cached {
            match self.validate_token(&cached.token) {
                Ok((client, student)) => {
                    if student.student_id == cached.student_id && student.student_id == username {
                        return Ok(AuthenticatedSession {
                            client,
                            student,
                            from_cache: true,
                            from_supplied_token: false,
                        });
                    }
                    self.delete_cached_token(username);
                }
                Err(ValidateTokenError::Invalid) => {
                    self.delete_cached_token(username);
                }
                Err(ValidateTokenError::Staged(err)) => return Err(err),
            }
        }

        if password.is_empty() {
            return Err(token_validation_error());
        }

        let token = (self.token_provider)(username, password, self.timeout)
            .map_err(Self::staged_auth_error)?;
        if token.is_empty() {
            return Err(Self::staged_auth_error(AuthError::from(
                AuthFailureReason::Unknown,
            )));
        }
        let (client, student) = match self.validate_token(&token) {
            Ok(pair) => pair,
            Err(ValidateTokenError::Invalid) => return Err(token_validation_error()),
            Err(ValidateTokenError::Staged(err)) => return Err(err),
        };
        if student.student_id != username {
            return Err(token_validation_error());
        }
        if write_token_cache {
            let _ = self.token_store.save(username, &token, &student.student_id);
        }
        Ok(AuthenticatedSession {
            client,
            student,
            from_cache: false,
            from_supplied_token: false,
        })
    }

    /// Validate an external bearer token against `username` and save it to the token store.
    pub fn import_auth_token(
        &self,
        username: &str,
        token: &str,
    ) -> Result<StudentProfile, ImportTokenError> {
        if username.is_empty() {
            return Err(ImportTokenError::Auth(AuthError::from(
                AuthFailureReason::TokenExchangeFailed,
            )));
        }
        let Some(normalized) = normalize_auth_token(Some(token))
            .map_err(|err| ImportTokenError::Auth(AuthError::from(err.reason)))?
        else {
            return Err(ImportTokenError::Auth(AuthError::from(
                AuthFailureReason::TokenExchangeFailed,
            )));
        };
        let (_client, student) = match self.validate_token(normalized) {
            Ok(pair) => pair,
            Err(ValidateTokenError::Invalid) => {
                return Err(ImportTokenError::Auth(AuthError::from(
                    AuthFailureReason::TokenExchangeFailed,
                )));
            }
            Err(ValidateTokenError::Staged(err)) => {
                return Err(ImportTokenError::Auth(AuthError::from(err.reason)));
            }
        };
        if student.student_id != username {
            return Err(ImportTokenError::Auth(AuthError::from(
                AuthFailureReason::TokenExchangeFailed,
            )));
        }
        self.token_store
            .save(username, normalized, &student.student_id)
            .map_err(ImportTokenError::Store)?;
        Ok(student)
    }

    /// Exchange a transient `of.swu.edu.cn` CAS cookie header for a bearer token,
    /// verify it belongs to `username`, and save only the token (never the cookie).
    pub fn import_from_cas_cookie(
        &self,
        username: &str,
        raw_cookie: &str,
    ) -> Result<StudentProfile, ImportTokenError> {
        if username.trim().is_empty() {
            return Err(ImportTokenError::Auth(AuthError::from(
                AuthFailureReason::TokenExchangeFailed,
            )));
        }
        let token = (self.cookie_authenticator)(raw_cookie, self.timeout)
            .map_err(ImportTokenError::Auth)?;
        self.import_auth_token(username, &token)
    }

    /// Run staged read-only diagnostics without reaching the submit endpoint.
    pub fn diagnose(
        &self,
        username: &str,
        password: &str,
        read_token_cache: bool,
        write_token_cache: bool,
    ) -> DoctorReport {
        let Ok(session) = self.authenticated_session(
            username,
            password,
            read_token_cache,
            write_token_cache,
            true,
        ) else {
            return DoctorReport {
                authentication: false,
                leave_policy: false,
                student_profile: false,
                dormitory_schema: false,
                checkin_api: false,
            };
        };

        let now = (self.now_shanghai)();
        let leave_policy = session
            .client
            .get_leave_record_set()
            .map(|set| {
                matches!(
                    set.evaluate(now),
                    VacationStatus::NoActiveLeave | VacationStatus::ActiveLeave
                )
            })
            .unwrap_or(false);

        let student_profile = true;
        let dormitory_schema = session.client.get_dormitory_info().is_ok();
        let checkin_api = session.client.get_transition().is_ok();

        DoctorReport {
            authentication: true,
            leave_policy,
            student_profile,
            dormitory_schema,
            checkin_api,
        }
    }

    fn prepare_context(
        &self,
        session: &AuthenticatedSession,
        transition: &Transition,
    ) -> Result<CheckinSubmission, ReadError> {
        let pending = transition.require_pending().map_err(|_| {
            ReadError::Stage(StageFailure {
                stage: FailureStage::Transition,
                category: ClientError::Schema.diagnostic_category(),
                status: CheckinStatus::DataError,
                retryable: false,
            })
        })?;
        let dormitory = Self::run_stage(FailureStage::Dormitory, || {
            session.client.get_dormitory_info()
        })?;
        Ok(CheckinSubmission {
            student: session.student.clone(),
            dormitory,
            transition: pending,
        })
    }

    fn prepare_pre_submit_with_session(
        &self,
        session: AuthenticatedSession,
    ) -> Result<PreSubmitReady, ReadError> {
        let leave_records = Self::run_stage(FailureStage::Leave, || {
            session.client.get_leave_record_set()
        })?;
        match leave_records.evaluate((self.now_shanghai)()) {
            VacationStatus::Unknown => {
                self.emit("签到失败（stage=leave，请假状态无法安全确认）");
                return Ok(PreSubmitReady::Early(CheckinStatus::DataError));
            }
            VacationStatus::ActiveLeave => {
                return Ok(PreSubmitReady::Early(CheckinStatus::OnLeave));
            }
            VacationStatus::NoActiveLeave => {}
        }

        let transition =
            Self::run_stage(FailureStage::Transition, || session.client.get_transition())?;
        let Some(transition) = transition else {
            return Ok(PreSubmitReady::Early(CheckinStatus::NoTask));
        };
        if transition.is_checked_in() {
            return Ok(PreSubmitReady::Early(CheckinStatus::AlreadyCheckedIn));
        }

        let submission = self.prepare_context(&session, &transition)?;
        Ok(PreSubmitReady::Ready {
            client: session.client,
            submission,
        })
    }

    fn prepare_pre_submit(
        &self,
        username: &str,
        password: &str,
        allow_cached_session_recovery: bool,
    ) -> Result<PreSubmitReady, PreSubmitError> {
        let session = self
            .authenticated_session(username, password, true, true, true)
            .map_err(PreSubmitError::Auth)?;
        let from_cache = session.from_cache;
        let from_supplied_token = session.from_supplied_token;

        match self.prepare_pre_submit_with_session(session) {
            Ok(ready) => Ok(ready),
            Err(ReadError::Stage(failure)) => Err(PreSubmitError::Stage(failure)),
            Err(ReadError::SessionExpired(stage)) => {
                let recoverable = allow_cached_session_recovery
                    && (from_cache || (from_supplied_token && !password.is_empty()));
                if !recoverable {
                    return Err(PreSubmitError::Stage(StageFailure {
                        stage,
                        category: "认证会话失效".to_owned(),
                        status: CheckinStatus::DataError,
                        retryable: false,
                    }));
                }

                if from_cache {
                    self.delete_cached_token(username);
                } else if from_supplied_token {
                    self.emit("预置认证令牌已失效，回退至账号密码认证");
                }

                let fresh = self
                    .authenticated_session(username, password, false, true, false)
                    .map_err(PreSubmitError::Auth)?;
                match self.prepare_pre_submit_with_session(fresh) {
                    Ok(ready) => Ok(ready),
                    Err(ReadError::Stage(failure)) => Err(PreSubmitError::Stage(failure)),
                    Err(ReadError::SessionExpired(fresh_stage)) => {
                        self.delete_cached_token(username);
                        Err(PreSubmitError::Stage(StageFailure {
                            stage: fresh_stage,
                            category: "认证会话失效".to_owned(),
                            status: CheckinStatus::DataError,
                            retryable: false,
                        }))
                    }
                }
            }
        }
    }

    fn confirm_checkin(&self, client: &dyn SwuApiClient) -> bool {
        for delay_ms in CONFIRM_DELAYS_MS {
            if delay_ms > 0 {
                (self.sleep)(Duration::from_millis(delay_ms));
            }
            match Self::run_stage(FailureStage::Confirm, || client.get_transition()) {
                Ok(Some(transition)) if transition.is_checked_in() => return true,
                Ok(_) => {}
                Err(ReadError::SessionExpired(_)) => {
                    self.emit("签到状态确认失败（stage=confirm，认证会话失效）");
                }
                Err(ReadError::Stage(failure)) => {
                    self.diagnose_stage_failure(&failure, "签到状态确认失败");
                }
            }
        }
        false
    }

    fn submit_checkin(
        &self,
        client: &dyn SwuApiClient,
        submission: &CheckinSubmission,
    ) -> CheckinStatus {
        let now = (self.now_shanghai)();
        let today = now.date_naive().to_string();
        let payload = build_checkin_payload(submission, &today, now.timestamp_millis());
        let response_payload =
            match client.submit_checkin_form(&submission.transition.form_id, &payload) {
                Ok(payload) => payload,
                Err(err) if err.is_request_error() => {
                    let failure = StageFailure {
                        stage: FailureStage::Submit,
                        category: err.diagnostic_category(),
                        status: CheckinStatus::DataError,
                        retryable: false,
                    };
                    self.diagnose_stage_failure(&failure, "签到失败");
                    if self.confirm_checkin(client) {
                        return CheckinStatus::Success;
                    }
                    self.emit("签到请求结果不明确，且未能确认服务端签到状态");
                    return CheckinStatus::DataError;
                }
                Err(err) => {
                    let failure = StageFailure {
                        stage: FailureStage::Submit,
                        category: err.diagnostic_category(),
                        status: CheckinStatus::DataError,
                        retryable: false,
                    };
                    self.diagnose_stage_failure(&failure, "签到失败");
                    return CheckinStatus::DataError;
                }
            };

        let business_success = business_response_succeeded(&response_payload);
        if self.confirm_checkin(client) {
            return CheckinStatus::Success;
        }
        if business_success {
            self.emit("签到失败（stage=confirm，服务端状态未确认）");
        } else {
            let classification = business_response_diagnostic(&response_payload);
            self.emit(&format!(
                "签到失败（stage=submit，{classification}），且服务端状态未变更"
            ));
        }
        CheckinStatus::DataError
    }

    fn check_in_attempt(&self, username: &str, password: &str) -> AttemptOutcome {
        match self.prepare_pre_submit(username, password, true) {
            Ok(PreSubmitReady::Early(status)) => Self::status_outcome(status),
            Ok(PreSubmitReady::Ready { client, submission }) => {
                // Never retry outer loop once submit has been reached.
                AttemptOutcome {
                    status: self.submit_checkin(client.as_ref(), &submission),
                    retryable: false,
                }
            }
            Err(PreSubmitError::Auth(failure)) => {
                self.emit(&format!(
                    "签到失败（stage={}，{}）",
                    failure.stage.as_str(),
                    failure.category
                ));
                AttemptOutcome {
                    status: auth_failure_status(failure.reason),
                    retryable: failure.retryable,
                }
            }
            Err(PreSubmitError::Stage(failure)) => {
                self.diagnose_stage_failure(&failure, "签到失败");
                AttemptOutcome {
                    status: failure.status,
                    retryable: failure.retryable,
                }
            }
        }
    }

    pub fn check_in_once(&self, username: &str, password: &str) -> CheckinStatus {
        self.check_in_attempt(username, password).status
    }

    pub fn probe_once(&self, username: &str, password: &str) -> CheckinStatus {
        match self.prepare_pre_submit(username, password, false) {
            Ok(PreSubmitReady::Early(status)) => status,
            Ok(PreSubmitReady::Ready { .. }) => CheckinStatus::ProbePending,
            Err(PreSubmitError::Auth(failure)) => {
                self.emit(&format!(
                    "签到检测失败（stage={}，{}）",
                    failure.stage.as_str(),
                    failure.category
                ));
                auth_failure_status(failure.reason)
            }
            Err(PreSubmitError::Stage(failure)) => {
                self.diagnose_stage_failure(&failure, "签到检测失败");
                failure.status
            }
        }
    }

    pub fn run_checkin(
        &self,
        username: &str,
        password: &str,
        max_attempts: u32,
        retry_delay_secs: u64,
    ) -> CheckinResult {
        let max_attempts = max_attempts.max(1);
        let started = (self.clock)();
        let mut last_outcome = AttemptOutcome {
            status: CheckinStatus::DataError,
            retryable: false,
        };
        let mut completed_attempts = 0;

        for attempt in 1..=max_attempts {
            completed_attempts = attempt;
            last_outcome = self.check_in_attempt(username, password);
            if !last_outcome.retryable || attempt >= max_attempts {
                break;
            }
            let multiplier = 1u64.checked_shl(attempt - 1).unwrap_or(u64::MAX);
            let wait_secs = retry_delay_secs.saturating_mul(multiplier);
            self.emit(&format!(
                "第 {attempt}/{max_attempts} 次失败（{}），{wait_secs} 秒后重试",
                last_outcome.status.message()
            ));
            let base = Duration::from_secs(wait_secs);
            let jitter = (self.retry_jitter)(base);
            (self.sleep)(base.saturating_add(jitter));
        }

        let duration_ms = (self.clock)()
            .saturating_sub(started)
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        CheckinResult::from_status(
            last_outcome.status,
            completed_attempts,
            duration_ms,
            RunMode::Checkin,
        )
        .expect("checkin status and attempt count always satisfy schema v1")
    }

    pub fn run_probe(&self, username: &str, password: &str) -> CheckinResult {
        let started = (self.clock)();
        let status = self.probe_once(username, password);
        let duration_ms = (self.clock)()
            .saturating_sub(started)
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        CheckinResult::from_status(status, 1, duration_ms, RunMode::Probe)
            .expect("probe status always satisfies schema v1")
    }
}
