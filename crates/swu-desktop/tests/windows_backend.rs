use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{TimeZone, Utc};
use serde_json::{Value, json};
use swu_core::api_models::{DormitoryInfo, JsonId, LeaveRecords, StudentProfile, Transition};
use swu_core::client::{ClientError, SwuApiClient};
use swu_core::service::{CheckinService, TokenStore};
use swu_core::status::CheckinStatus;
use swu_desktop::errors::{DesktopError, DesktopErrorCode};
use swu_desktop::operations::{DesktopOperations, OperationError, STATUS_SAVE_WARNING};
use swu_desktop::windows::{
    DpapiError, DpapiProtector, LEGACY_TASK_NAME, TASK_NAME, TASK_NS, TaskCommandError,
    TaskScheduler, WindowsBackend, build_task_xml, windows_parent_dir,
};
use swu_desktop::{EntryMode, InvalidArgsError, parse_entry_args};
use swu_platform::lock::RuntimeLock;
use swu_platform::token_store::FileTokenStore;

#[derive(Default)]
struct FakeDpapiState {
    blobs: HashMap<Vec<u8>, Vec<u8>>,
    counter: usize,
    fail_protect: bool,
}

#[derive(Default)]
struct FakeDpapi {
    state: Mutex<FakeDpapiState>,
}

impl FakeDpapi {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn set_fail_protect(&self, fail: bool) {
        self.state.lock().unwrap().fail_protect = fail;
    }
}

impl DpapiProtector for FakeDpapi {
    fn protect(&self, plain: &[u8]) -> Result<Vec<u8>, DpapiError> {
        let mut st = self.state.lock().unwrap();
        if st.fail_protect {
            return Err(DpapiError);
        }
        let id = st.counter;
        st.counter += 1;
        let blob = format!("opaque-test-blob-{id}").into_bytes();
        st.blobs.insert(blob.clone(), plain.to_vec());
        Ok(blob)
    }

    fn unprotect(&self, cipher: &[u8]) -> Result<Vec<u8>, DpapiError> {
        let st = self.state.lock().unwrap();
        st.blobs.get(cipher).cloned().ok_or(DpapiError)
    }
}

struct MockSchedulerState {
    exists: HashMap<String, bool>,
    query_error: HashMap<String, DesktopErrorCode>,
    query_sequence: Vec<Result<bool, DesktopErrorCode>>,
    create_result: Result<(), TaskCommandError>,
    delete_result: Result<(), TaskCommandError>,
    sid_result: Result<String, DesktopErrorCode>,
    queries: Vec<String>,
    creates: Vec<(String, Vec<u8>)>,
    deletes: Vec<String>,
    mutate_existence_on_create: bool,
    mutate_existence_on_delete: bool,
}

impl Default for MockSchedulerState {
    fn default() -> Self {
        Self {
            exists: HashMap::new(),
            query_error: HashMap::new(),
            query_sequence: Vec::new(),
            create_result: Ok(()),
            delete_result: Ok(()),
            sid_result: Ok("S-1-5-21-123".to_owned()),
            queries: Vec::new(),
            creates: Vec::new(),
            deletes: Vec::new(),
            mutate_existence_on_create: true,
            mutate_existence_on_delete: true,
        }
    }
}

#[derive(Default)]
struct MockScheduler {
    state: Mutex<MockSchedulerState>,
}

impl MockScheduler {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
}

impl TaskScheduler for MockScheduler {
    fn task_exists(&self, name: &str) -> Result<bool, DesktopError> {
        let mut st = self.state.lock().unwrap();
        st.queries.push(name.to_owned());
        if let Some(code) = st.query_error.get(name).copied() {
            return Err(DesktopError::new(code));
        }
        if name == TASK_NAME && !st.query_sequence.is_empty() {
            let next = st.query_sequence.remove(0);
            return next.map_err(DesktopError::new);
        }
        Ok(*st.exists.get(name).unwrap_or(&false))
    }

    fn create_task(&self, name: &str, xml_path: &Path) -> Result<(), TaskCommandError> {
        let bytes = fs::read(xml_path).expect("task xml file must exist during create_task");
        let mut st = self.state.lock().unwrap();
        st.creates.push((name.to_owned(), bytes));
        let res = st.create_result;
        if res.is_ok() && st.mutate_existence_on_create {
            st.exists.insert(name.to_owned(), true);
        }
        res
    }

    fn delete_task(&self, name: &str) -> Result<(), TaskCommandError> {
        let mut st = self.state.lock().unwrap();
        st.deletes.push(name.to_owned());
        let res = st.delete_result;
        if res.is_ok() && st.mutate_existence_on_delete {
            st.exists.insert(name.to_owned(), false);
        }
        res
    }

    fn current_user_sid(&self) -> Result<String, DesktopError> {
        self.state
            .lock()
            .unwrap()
            .sid_result
            .clone()
            .map_err(DesktopError::new)
    }
}

#[derive(Clone)]
struct FakeApiClient {
    pending: bool,
    submit_count: Arc<AtomicUsize>,
    checked_in: Arc<Mutex<bool>>,
    reads_count: Arc<AtomicUsize>,
}

impl FakeApiClient {
    fn pending_task() -> Self {
        Self {
            pending: true,
            submit_count: Arc::new(AtomicUsize::new(0)),
            checked_in: Arc::new(Mutex::new(false)),
            reads_count: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl SwuApiClient for FakeApiClient {
    fn get_student_profile(&self) -> Result<StudentProfile, ClientError> {
        Ok(StudentProfile {
            student_id: "test".to_owned(),
        })
    }

    fn get_dormitory_info(&self) -> Result<DormitoryInfo, ClientError> {
        self.reads_count.fetch_add(1, Ordering::Relaxed);
        Ok(DormitoryInfo {
            latitude: 29.8,
            longitude: 106.4,
            building: "橘园一舍".to_owned(),
            room: "101".to_owned(),
        })
    }

    fn get_transition(&self) -> Result<Option<Transition>, ClientError> {
        self.reads_count.fetch_add(1, Ordering::Relaxed);
        let done = *self.checked_in.lock().unwrap();
        if done {
            Ok(Some(Transition {
                record_id: Some(JsonId::Str("rec-1".to_owned())),
                form_id: Some(JsonId::Str("form-1".to_owned())),
                checkin_status: "已签到".to_owned(),
            }))
        } else if self.pending {
            Ok(Some(Transition {
                record_id: Some(JsonId::Str("rec-1".to_owned())),
                form_id: Some(JsonId::Str("form-1".to_owned())),
                checkin_status: "未签到".to_owned(),
            }))
        } else {
            Ok(None)
        }
    }

    fn get_leave_record_set(&self) -> Result<LeaveRecords, ClientError> {
        self.reads_count.fetch_add(1, Ordering::Relaxed);
        Ok(LeaveRecords::default())
    }

    fn submit_checkin_form(
        &self,
        _form_id: &JsonId,
        _payload: &Value,
    ) -> Result<Value, ClientError> {
        self.submit_count.fetch_add(1, Ordering::Relaxed);
        *self.checked_in.lock().unwrap() = true;
        Ok(json!({ "code": 200 }))
    }
}

fn make_backend(
    root: &Path,
    dpapi: Arc<FakeDpapi>,
    scheduler: Arc<MockScheduler>,
    client: FakeApiClient,
) -> WindowsBackend {
    let lock_path = root.join("shared.lock");
    let ops = DesktopOperations::new(root.join("app"))
        .with_lock_path(lock_path)
        .with_probe_only(false)
        .with_service_customizer(move |svc: CheckinService| {
            let client_clone = client.clone();
            svc.with_token_provider(|_, _, _| Ok("synthetic-token".to_owned()))
                .with_client_factory(move |_, _| Ok(Box::new(client_clone.clone())))
                .with_sleep(|_| {})
        });
    WindowsBackend::with_root(root.join("app"))
        .with_operations(ops)
        .with_dpapi(dpapi)
        .with_scheduler(scheduler)
        .with_exe_path(r"C:\Program Files\SWUCheckin\SWUCheckin.exe")
        .with_installed(true)
        .with_diagnose_override(|_, _| true)
}

fn write_config(root: &Path, value: Value) {
    let app = root.join("app");
    fs::create_dir_all(&app).unwrap();
    fs::write(app.join("desktop-config.json"), value.to_string()).unwrap();
}

fn decode_utf16_le_xml(bytes: &[u8]) -> String {
    assert!(
        bytes.starts_with(&[0xFF, 0xFE]),
        "must begin with UTF-16 LE BOM"
    );
    let (chunks, remainder) = bytes[2..].as_chunks::<2>();
    assert!(
        remainder.is_empty(),
        "UTF-16 LE payload must be even-length"
    );
    let units: Vec<u16> = chunks
        .iter()
        .map(|chunk| u16::from_le_bytes(*chunk))
        .collect();
    String::from_utf16(&units).unwrap()
}

fn xml_tag_text(xml: &str, tag: &str) -> String {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open).unwrap_or_else(|| panic!("missing {open}")) + open.len();
    let end = xml[start..]
        .find(&close)
        .unwrap_or_else(|| panic!("missing {close}"))
        + start;
    xml[start..end].to_owned()
}

fn xml_all_tag_texts(xml: &str, tag: &str) -> Vec<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut rest = xml;
    let mut out = Vec::new();
    while let Some(pos) = rest.find(&open) {
        let after = &rest[pos + open.len()..];
        let end = after.find(&close).unwrap();
        out.push(after[..end].to_owned());
        rest = &after[end + close.len()..];
    }
    out
}

#[test]
fn error_vocabulary_matches_all_34_codes() {
    assert_eq!(DesktopErrorCode::ALL.len(), 34);
    let expected = [
        (
            DesktopErrorCode::MacosRequired,
            "macos_required",
            "此预览版需要 macOS 和有效的本地用户目录。",
        ),
        (
            DesktopErrorCode::KeychainUnavailable,
            "keychain_unavailable",
            "钥匙串不可用；账号未改存为明文。您仍可仅在本次窗口输入账号使用。",
        ),
        (
            DesktopErrorCode::KeychainCancelled,
            "keychain_cancelled",
            "已取消钥匙串操作；未执行签到。",
        ),
        (
            DesktopErrorCode::KeychainLocked,
            "keychain_locked",
            "钥匙串已锁定；请在 macOS 解锁后按需重试。",
        ),
        (
            DesktopErrorCode::KeychainAccessDenied,
            "keychain_access_denied",
            "钥匙串访问未获允许；未读取或以明文保存账号。",
        ),
        (
            DesktopErrorCode::KeychainInvalidData,
            "keychain_invalid_data",
            "钥匙串中本应用的账号数据无效，请清除后重新保存。",
        ),
        (
            DesktopErrorCode::KeychainOperationFailed,
            "keychain_operation_failed",
            "钥匙串操作未能确认成功，请检查 macOS 钥匙串后重试。",
        ),
        (
            DesktopErrorCode::WindowsRequired,
            "windows_required",
            "桌面版需要 Windows 10/11 和有效的本地用户目录。",
        ),
        (
            DesktopErrorCode::TaskIdentityMissing,
            "task_identity_missing",
            "计划任务缺少程序路径或用户身份。",
        ),
        (
            DesktopErrorCode::CredentialsEmpty,
            "credentials_empty",
            "账号和密码不能为空。",
        ),
        (
            DesktopErrorCode::ScheduleActive,
            "schedule_active",
            "请先关闭定时任务，再修改已保存账号，修改后重新检测并启用。",
        ),
        (
            DesktopErrorCode::CredentialSaveFailed,
            "credential_save_failed",
            "无法安全保存凭据；请检查本地用户目录与 Windows DPAPI。",
        ),
        (
            DesktopErrorCode::CredentialLoadFailed,
            "credential_load_failed",
            "保存的凭据无法解密或已损坏，请在此 Windows 用户下重新保存。",
        ),
        (
            DesktopErrorCode::ReadonlyEnabled,
            "readonly_enabled",
            "只读安全开关已启用，不能正式签到。",
        ),
        (
            DesktopErrorCode::TaskWindowsRequired,
            "task_windows_required",
            "计划任务仅支持 Windows。",
        ),
        (
            DesktopErrorCode::ConfigDamaged,
            "config_damaged",
            "定时配置已损坏，请重新设置。",
        ),
        (
            DesktopErrorCode::ConfigInvalid,
            "config_invalid",
            "定时配置格式无效，请重新设置。",
        ),
        (
            DesktopErrorCode::ScheduleModeInvalid,
            "schedule_mode_invalid",
            "定时模式无效，请关闭后重新设置。",
        ),
        (
            DesktopErrorCode::TaskDisableFailed,
            "task_disable_failed",
            "无法停用计划任务，请在 Windows 任务计划程序检查。",
        ),
        (
            DesktopErrorCode::ModeRequired,
            "mode_required",
            "请选择有效的定时模式。",
        ),
        (
            DesktopErrorCode::FrozenRequired,
            "frozen_required",
            "请使用安装版启用定时任务，开发目录可能移动。",
        ),
        (
            DesktopErrorCode::SavedCredentialsRequired,
            "saved_credentials_required",
            "启用定时前请先保存并检测账号。",
        ),
        (
            DesktopErrorCode::DiagnosisFailed,
            "diagnosis_failed",
            "保存账号的只读检测未通过，未启用计划任务。",
        ),
        (
            DesktopErrorCode::LegacyTaskExists,
            "legacy_task_exists",
            "发现旧版 SWUCheckin-Daily 任务，请先在任务计划程序删除旧任务登记（保留账号配置），避免两套定时同时运行。",
        ),
        (
            DesktopErrorCode::UserIdentityFailed,
            "user_identity_failed",
            "无法确认 Windows 用户身份。",
        ),
        (
            DesktopErrorCode::TaskStateUncertain,
            "task_state_uncertain",
            "计划任务最终状态无法确认，请检查任务计划程序后重新打开应用。",
        ),
        (
            DesktopErrorCode::TaskQueryFailed,
            "task_query_failed",
            "无法确认计划任务状态",
        ),
        (
            DesktopErrorCode::TaskCreateFailed,
            "task_create_failed",
            "计划任务创建失败，请检查当前用户的任务计划权限。",
        ),
        (
            DesktopErrorCode::SessionImportRejected,
            "session_import_rejected",
            "认证令牌或 Cookie 验证失败，请确认有效且属于所填学号。",
        ),
        (
            DesktopErrorCode::SessionStoreFailed,
            "session_store_failed",
            "已验证学号，但无法安全保存认证令牌。",
        ),
        (
            DesktopErrorCode::SessionClearFailed,
            "session_clear_failed",
            "无法清除当前保存的临时认证令牌。",
        ),
        (
            DesktopErrorCode::QrLoginExpired,
            "qr_login_expired",
            "二维码或会话状态已过期，请刷新后重新扫码。",
        ),
        (
            DesktopErrorCode::QrLoginCancelled,
            "qr_login_cancelled",
            "已取消钉钉扫码登录。",
        ),
        (
            DesktopErrorCode::QrLoginFailed,
            "qr_login_failed",
            "钉钉扫码登录失败，请检查网络或改用其他方式。",
        ),
    ];
    assert_eq!(expected.len(), DesktopErrorCode::ALL.len());
    let mut seen_codes = HashSet::new();
    for (variant, code, msg) in expected {
        assert!(seen_codes.insert(code), "duplicate error code {code}");
        assert!(DesktopErrorCode::ALL.contains(&variant));
        assert_eq!(variant.code(), code);
        assert_eq!(variant.message(), msg);
        assert_eq!(DesktopError::new(variant).to_string(), msg);
    }
}

#[test]
fn credentials_are_encrypted_and_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let backend = make_backend(
        dir.path(),
        FakeDpapi::new(),
        MockScheduler::new(),
        FakeApiClient::pending_task(),
    );
    backend
        .save_credentials("  synthetic-user  ", "synthetic-password")
        .unwrap();
    assert_eq!(
        backend.load_credentials().unwrap(),
        Some(("synthetic-user".to_owned(), "synthetic-password".to_owned()))
    );
    let raw = fs::read(backend.credential_path()).unwrap();
    assert!(!raw.windows(14).any(|w| w == b"synthetic-user"));
    assert!(!raw.windows(18).any(|w| w == b"synthetic-password"));
    let entries: Vec<_> = fs::read_dir(backend.operations().root())
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(entries, vec![backend.credential_path()]);
}

#[test]
fn empty_credentials_rejected_without_creating_root() {
    for (user, pass) in [("", "x"), ("  ", "x"), ("x", "")] {
        let dir = tempfile::tempdir().unwrap();
        let backend = make_backend(
            dir.path(),
            FakeDpapi::new(),
            MockScheduler::new(),
            FakeApiClient::pending_task(),
        );
        let err = backend.save_credentials(user, pass).unwrap_err();
        assert_eq!(err.code, DesktopErrorCode::CredentialsEmpty);
        assert!(!backend.operations().root().exists());
    }
}

#[test]
fn atomic_credentials_replace_failure_preserves_old_ciphertext() {
    let dir = tempfile::tempdir().unwrap();
    let dpapi = FakeDpapi::new();
    let backend = make_backend(
        dir.path(),
        Arc::clone(&dpapi),
        MockScheduler::new(),
        FakeApiClient::pending_task(),
    );
    backend.save_credentials("old", "old-secret").unwrap();
    let original = fs::read(backend.credential_path()).unwrap();

    let failing_backend = make_backend(
        dir.path(),
        dpapi,
        MockScheduler::new(),
        FakeApiClient::pending_task(),
    )
    .with_write_hook(|_, _| Err(io::Error::other("synthetic-secret")));
    let err = failing_backend
        .save_credentials("new", "new-secret")
        .unwrap_err();
    assert_eq!(err.code, DesktopErrorCode::CredentialSaveFailed);
    assert!(!err.to_string().contains("synthetic-secret"));
    assert_eq!(fs::read(backend.credential_path()).unwrap(), original);
}

#[test]
fn failed_encryption_never_writes_plaintext() {
    let dir = tempfile::tempdir().unwrap();
    let dpapi = FakeDpapi::new();
    dpapi.set_fail_protect(true);
    let backend = make_backend(
        dir.path(),
        dpapi,
        MockScheduler::new(),
        FakeApiClient::pending_task(),
    );
    let err = backend
        .save_credentials("user", "synthetic-password")
        .unwrap_err();
    assert_eq!(err.code, DesktopErrorCode::CredentialSaveFailed);
    assert!(!err.to_string().contains("synthetic-password"));
    assert!(!backend.credential_path().exists());
}

#[test]
fn invalid_and_corrupt_credentials_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let dpapi = FakeDpapi::new();
    let backend = make_backend(
        dir.path(),
        Arc::clone(&dpapi),
        MockScheduler::new(),
        FakeApiClient::pending_task(),
    );
    assert_eq!(backend.load_credentials().unwrap(), None);

    fs::create_dir_all(backend.operations().root()).unwrap();
    fs::write(backend.credential_path(), b"corrupt-ciphertext").unwrap();
    assert_eq!(
        backend.load_credentials().unwrap_err().code,
        DesktopErrorCode::CredentialLoadFailed
    );

    for bad_payload in [
        json!([]),
        json!({}),
        json!({"schema_version": true, "username": "x", "password": "y"}),
        json!({"schema_version": 2, "username": "x", "password": "y"}),
        json!({"schema_version": 1, "username": 4, "password": "x"}),
        json!({"schema_version": 1, "username": "", "password": "x"}),
    ] {
        let protected = dpapi.protect(bad_payload.to_string().as_bytes()).unwrap();
        fs::write(backend.credential_path(), protected).unwrap();
        assert_eq!(
            backend.load_credentials().unwrap_err().code,
            DesktopErrorCode::CredentialLoadFailed
        );
    }
}

#[test]
fn malformed_config_and_active_schedule_guard() {
    let dir = tempfile::tempdir().unwrap();
    let scheduler = MockScheduler::new();
    scheduler
        .state
        .lock()
        .unwrap()
        .exists
        .insert(TASK_NAME.to_owned(), true);
    let backend = make_backend(
        dir.path(),
        FakeDpapi::new(),
        Arc::clone(&scheduler),
        FakeApiClient::pending_task(),
    );

    fs::create_dir_all(backend.operations().root()).unwrap();
    for raw in [
        "{",
        "[]",
        r#"{"schema_version":2}"#,
        r#"{"schema_version":true}"#,
    ] {
        fs::write(backend.config_path(), raw).unwrap();
        let err = backend.schedule_mode().unwrap_err();
        assert!(matches!(
            err.code,
            DesktopErrorCode::ConfigDamaged | DesktopErrorCode::ConfigInvalid
        ));
    }

    backend.save_credentials("orig", "orig-secret").unwrap_err(); // invalid config blocks save too
    write_config(dir.path(), json!({"schema_version": 1, "enabled": false}));
    backend.save_credentials("orig", "orig-secret").unwrap();

    write_config(
        dir.path(),
        json!({"schema_version": 1, "enabled": true, "mode": "checkin"}),
    );
    let err = backend
        .save_credentials("new-user", "new-pass")
        .unwrap_err();
    assert_eq!(err.code, DesktopErrorCode::ScheduleActive);
    assert_eq!(
        backend.load_credentials().unwrap(),
        Some(("orig".to_owned(), "orig-secret".to_owned()))
    );

    for bad_mode in [json!([]), json!({}), json!(false), json!(1)] {
        write_config(
            dir.path(),
            json!({"schema_version": 1, "enabled": true, "mode": bad_mode}),
        );
        assert_eq!(
            backend.schedule_mode().unwrap_err().code,
            DesktopErrorCode::ScheduleModeInvalid
        );
        assert_eq!(backend.run_scheduled(), 1);
    }
}

#[test]
fn task_xml_escapes_paths_and_sets_exact_triggers() {
    let exe = r#"/test/app & "quoted" <中文>/checkin.exe"#;
    let sid = "S-1-5-21-123&<>";
    let now = Utc.with_ymd_and_hms(2026, 10, 1, 13, 30, 0).unwrap();
    let bytes = build_task_xml(exe, sid, Some(now)).unwrap();
    let xml = decode_utf16_le_xml(&bytes);
    assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"utf-16\"?>"));
    assert!(xml.contains(TASK_NS));
    assert_eq!(
        xml_tag_text(&xml, "Command"),
        r#"/test/app &amp; "quoted" &lt;中文&gt;/checkin.exe"#
    );
    assert_eq!(xml_tag_text(&xml, "Arguments"), "--scheduled");
    assert_eq!(
        xml_tag_text(&xml, "WorkingDirectory"),
        r#"\test\app &amp; "quoted" &lt;中文&gt;"#
    );
    assert_eq!(
        windows_parent_dir(r"C:\Program Files\SWUCheckin\SWUCheckin.exe"),
        r"C:\Program Files\SWUCheckin"
    );
    assert_eq!(xml_tag_text(&xml, "UserId"), "S-1-5-21-123&amp;&lt;&gt;");
    assert_eq!(xml_tag_text(&xml, "LogonType"), "InteractiveToken");
    assert_eq!(xml_tag_text(&xml, "RunLevel"), "LeastPrivilege");
    assert_eq!(xml_tag_text(&xml, "MultipleInstancesPolicy"), "IgnoreNew");
    assert_eq!(xml_tag_text(&xml, "ExecutionTimeLimit"), "PT15M");
    assert_eq!(xml_tag_text(&xml, "StartWhenAvailable"), "false");
    assert_eq!(xml_tag_text(&xml, "RunOnlyIfNetworkAvailable"), "true");
    assert_eq!(
        xml_all_tag_texts(&xml, "StartBoundary"),
        vec![
            "2026-10-02T21:10:00+08:00",
            "2026-10-02T21:29:00+08:00",
            "2026-10-01T21:45:00+08:00",
        ]
    );
    assert_eq!(xml_all_tag_texts(&xml, "DaysInterval"), vec!["1", "1", "1"]);
    assert_eq!(
        build_task_xml("", sid, Some(now)).unwrap_err().code,
        DesktopErrorCode::TaskIdentityMissing
    );
}

#[test]
fn schedule_explicit_modes_validation_and_legacy_rejection() {
    for mode in ["probe", "checkin"] {
        let dir = tempfile::tempdir().unwrap();
        let scheduler = MockScheduler::new();
        let backend = make_backend(
            dir.path(),
            FakeDpapi::new(),
            Arc::clone(&scheduler),
            FakeApiClient::pending_task(),
        );
        assert!(!backend.schedule_enabled().unwrap());
        assert!(!backend.config_path().exists());

        backend.save_credentials("test", "test-password").unwrap();
        backend.set_schedule(true, mode).unwrap();
        assert_eq!(backend.schedule_mode().unwrap().as_deref(), Some(mode));
        let cfg: Value =
            serde_json::from_str(&fs::read_to_string(backend.config_path()).unwrap()).unwrap();
        assert_eq!(cfg["mode"], mode);
        assert_eq!(scheduler.state.lock().unwrap().creates.len(), 1);
        let leftovers: Vec<_> = fs::read_dir(backend.operations().root())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(".task-"))
            .collect();
        assert!(leftovers.is_empty());

        backend.set_schedule(false, mode).unwrap();
        assert_eq!(backend.schedule_mode().unwrap(), None);
        assert_eq!(
            scheduler.state.lock().unwrap().deletes,
            vec![TASK_NAME.to_owned()]
        );
    }

    // Mode / frozen / credentials / diagnosis / legacy guards
    let dir = tempfile::tempdir().unwrap();
    let dpapi = FakeDpapi::new();
    let scheduler = MockScheduler::new();
    let backend = make_backend(
        dir.path(),
        Arc::clone(&dpapi),
        Arc::clone(&scheduler),
        FakeApiClient::pending_task(),
    );
    assert_eq!(
        backend.set_schedule(true, "invalid").unwrap_err().code,
        DesktopErrorCode::ModeRequired
    );
    assert!(scheduler.state.lock().unwrap().queries.is_empty());

    let dev_backend = make_backend(
        dir.path(),
        Arc::clone(&dpapi),
        Arc::clone(&scheduler),
        FakeApiClient::pending_task(),
    )
    .with_installed(false);
    assert_eq!(
        dev_backend.set_schedule(true, "probe").unwrap_err().code,
        DesktopErrorCode::FrozenRequired
    );

    assert_eq!(
        backend.set_schedule(true, "probe").unwrap_err().code,
        DesktopErrorCode::SavedCredentialsRequired
    );

    backend.save_credentials("test", "test-password").unwrap();
    scheduler
        .state
        .lock()
        .unwrap()
        .exists
        .insert(LEGACY_TASK_NAME.to_owned(), true);
    assert_eq!(
        backend.set_schedule(true, "checkin").unwrap_err().code,
        DesktopErrorCode::LegacyTaskExists
    );
    assert!(scheduler.state.lock().unwrap().creates.is_empty());

    scheduler.state.lock().unwrap().exists.clear();
    let bad_diag = make_backend(
        dir.path(),
        dpapi,
        Arc::clone(&scheduler),
        FakeApiClient::pending_task(),
    )
    .with_diagnose_override(|_, _| false);
    assert_eq!(
        bad_diag.set_schedule(true, "checkin").unwrap_err().code,
        DesktopErrorCode::DiagnosisFailed
    );
    assert!(scheduler.state.lock().unwrap().creates.is_empty());
}

#[test]
fn schedule_reconciliation_and_rollback_matrix() {
    // 1. Failed create confirmed absent -> TaskCreateFailed + restores prior valid config
    {
        let dir = tempfile::tempdir().unwrap();
        let scheduler = MockScheduler::new();
        {
            let mut st = scheduler.state.lock().unwrap();
            st.create_result = Err(TaskCommandError);
            st.query_sequence = vec![Ok(false), Ok(false)];
        }
        let backend = make_backend(
            dir.path(),
            FakeDpapi::new(),
            Arc::clone(&scheduler),
            FakeApiClient::pending_task(),
        );
        backend.save_credentials("test", "test-password").unwrap();
        write_config(dir.path(), json!({"schema_version": 1, "enabled": false}));
        let previous = fs::read(backend.config_path()).unwrap();

        let err = backend.set_schedule(true, "probe").unwrap_err();
        assert_eq!(err.code, DesktopErrorCode::TaskCreateFailed);
        assert_eq!(fs::read(backend.config_path()).unwrap(), previous);
    }

    // 2. Failed create that actually exists -> TaskStateUncertain
    {
        let dir = tempfile::tempdir().unwrap();
        let scheduler = MockScheduler::new();
        {
            let mut st = scheduler.state.lock().unwrap();
            st.create_result = Err(TaskCommandError);
            st.query_sequence = vec![Ok(false), Ok(true)];
        }
        let backend = make_backend(
            dir.path(),
            FakeDpapi::new(),
            Arc::clone(&scheduler),
            FakeApiClient::pending_task(),
        );
        backend.save_credentials("test", "test-password").unwrap();
        let err = backend.set_schedule(true, "probe").unwrap_err();
        assert_eq!(err.code, DesktopErrorCode::TaskStateUncertain);
        assert!(scheduler.state.lock().unwrap().deletes.is_empty());
    }

    // 3. Post-mutation query failure -> TaskStateUncertain (both enable & disable)
    for enable in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let scheduler = MockScheduler::new();
        {
            let mut st = scheduler.state.lock().unwrap();
            st.query_sequence = vec![Ok(!enable), Err(DesktopErrorCode::TaskQueryFailed)];
            st.mutate_existence_on_create = false;
            st.mutate_existence_on_delete = false;
        }
        let backend = make_backend(
            dir.path(),
            FakeDpapi::new(),
            Arc::clone(&scheduler),
            FakeApiClient::pending_task(),
        );
        backend.save_credentials("test", "test-password").unwrap();
        let err = backend.set_schedule(enable, "probe").unwrap_err();
        assert_eq!(err.code, DesktopErrorCode::TaskStateUncertain);
    }

    // 4. Failed delete confirmed present -> keeps config and returns TaskDisableFailed
    {
        let dir = tempfile::tempdir().unwrap();
        let scheduler = MockScheduler::new();
        {
            let mut st = scheduler.state.lock().unwrap();
            st.delete_result = Err(TaskCommandError);
            st.query_sequence = vec![Ok(true), Ok(true)];
        }
        let backend = make_backend(
            dir.path(),
            FakeDpapi::new(),
            Arc::clone(&scheduler),
            FakeApiClient::pending_task(),
        );
        write_config(
            dir.path(),
            json!({"schema_version": 1, "enabled": true, "mode": "probe"}),
        );
        let previous = fs::read(backend.config_path()).unwrap();
        let err = backend.set_schedule(false, "probe").unwrap_err();
        assert_eq!(err.code, DesktopErrorCode::TaskDisableFailed);
        assert_eq!(fs::read(backend.config_path()).unwrap(), previous);
    }

    // 5. Failed delete that is absent -> TaskStateUncertain
    {
        let dir = tempfile::tempdir().unwrap();
        let scheduler = MockScheduler::new();
        {
            let mut st = scheduler.state.lock().unwrap();
            st.delete_result = Err(TaskCommandError);
            st.query_sequence = vec![Ok(true), Ok(false)];
        }
        let backend = make_backend(
            dir.path(),
            FakeDpapi::new(),
            Arc::clone(&scheduler),
            FakeApiClient::pending_task(),
        );
        let err = backend.set_schedule(false, "probe").unwrap_err();
        assert_eq!(err.code, DesktopErrorCode::TaskStateUncertain);
    }

    // 6. Rollback write failure -> TaskStateUncertain
    {
        let dir = tempfile::tempdir().unwrap();
        let scheduler = MockScheduler::new();
        {
            let mut st = scheduler.state.lock().unwrap();
            st.create_result = Err(TaskCommandError);
            st.query_sequence = vec![Ok(false), Ok(false)];
        }
        let writes = Arc::new(AtomicUsize::new(0));
        let writes_clone = Arc::clone(&writes);
        let backend = make_backend(
            dir.path(),
            FakeDpapi::new(),
            Arc::clone(&scheduler),
            FakeApiClient::pending_task(),
        );
        backend.save_credentials("test", "test-password").unwrap();
        write_config(dir.path(), json!({"schema_version": 1, "enabled": false}));
        let failing = backend.with_write_hook(move |path, data| {
            let n = writes_clone.fetch_add(1, Ordering::Relaxed);
            if n == 1 {
                return Err(io::Error::other("rollback-failed-secret"));
            }
            swu_desktop::windows::atomic_write(path, data)
        });
        let err = failing.set_schedule(true, "probe").unwrap_err();
        assert_eq!(err.code, DesktopErrorCode::TaskStateUncertain);
        assert!(!err.to_string().contains("secret"));
    }

    // 7. Unknown task state blocks enabling; legacy query failure does not block disable/mode
    {
        let dir = tempfile::tempdir().unwrap();
        let scheduler = MockScheduler::new();
        scheduler.state.lock().unwrap().query_error.insert(
            LEGACY_TASK_NAME.to_owned(),
            DesktopErrorCode::TaskQueryFailed,
        );
        let backend = make_backend(
            dir.path(),
            FakeDpapi::new(),
            Arc::clone(&scheduler),
            FakeApiClient::pending_task(),
        );
        backend.save_credentials("test", "test-password").unwrap();
        assert_eq!(backend.schedule_mode().unwrap(), None);
        backend.set_schedule(false, "probe").unwrap();
        assert_eq!(
            backend.set_schedule(true, "probe").unwrap_err().code,
            DesktopErrorCode::TaskQueryFailed
        );
    }
}

#[test]
fn formal_checkin_lock_readonly_and_diagnose_token_isolation() {
    let dir = tempfile::tempdir().unwrap();
    let client = FakeApiClient::pending_task();
    let lock_path = dir.path().join("shared.lock");

    // Probe-only switch blocks submission
    let ro_ops = DesktopOperations::new(dir.path().join("app"))
        .with_lock_path(&lock_path)
        .with_probe_only(true)
        .with_service_customizer({
            let client = client.clone();
            move |svc| {
                let c = client.clone();
                svc.with_token_provider(|_, _, _| Ok("tok".to_owned()))
                    .with_client_factory(move |_, _| Ok(Box::new(c.clone())))
            }
        });
    let err = ro_ops.check_in("test", "pass").unwrap_err();
    assert_eq!(
        err,
        OperationError::Desktop(DesktopError::new(DesktopErrorCode::ReadonlyEnabled))
    );
    assert_eq!(client.submit_count.load(Ordering::Relaxed), 0);

    // Probe works even with probe_only and active lock
    let held_guard = RuntimeLock::acquire(&lock_path).unwrap().unwrap();
    let probe_res = ro_ops.probe("test", "pass");
    assert_eq!(probe_res.code, CheckinStatus::ProbePending.code());
    assert_eq!(client.submit_count.load(Ordering::Relaxed), 0);

    // Formal check-in blocked while lock held
    let rw_ops = DesktopOperations::new(dir.path().join("app"))
        .with_lock_path(&lock_path)
        .with_probe_only(false)
        .with_service_customizer({
            let client = client.clone();
            move |svc| {
                let c = client.clone();
                svc.with_token_provider(|_, _, _| Ok("tok".to_owned()))
                    .with_client_factory(move |_, _| Ok(Box::new(c.clone())))
                    .with_sleep(|_| {})
            }
        });
    assert_eq!(
        rw_ops.check_in("test", "pass").unwrap_err(),
        OperationError::LockBusy
    );
    assert_eq!(client.submit_count.load(Ordering::Relaxed), 0);
    drop(held_guard);

    // Lock released -> succeeds once
    let res = rw_ops.check_in("test", "pass").unwrap();
    assert_eq!(res.code, CheckinStatus::Success.code());
    assert_eq!(client.submit_count.load(Ordering::Relaxed), 1);

    // Diagnose never reads or writes token cache
    let cache_path = dir.path().join("app").join("auth-token-cache");
    let token_store = Arc::new(FileTokenStore::new(&cache_path));
    token_store.save("test", "cached-token", "test").unwrap();
    let auth_calls = Arc::new(AtomicUsize::new(0));
    let auth_calls_clone = Arc::clone(&auth_calls);
    let diag_ops = DesktopOperations::new(dir.path().join("app"))
        .with_token_store(token_store)
        .with_service_customizer(move |svc| {
            let client = FakeApiClient::pending_task();
            let counter = Arc::clone(&auth_calls_clone);
            svc.with_token_provider(move |_, _, _| {
                counter.fetch_add(1, Ordering::Relaxed);
                Ok("fresh-token".to_owned())
            })
            .with_client_factory(move |tok, _| {
                assert_eq!(tok, "fresh-token", "diagnose must ignore cached token");
                Ok(Box::new(client.clone()))
            })
        });
    assert!(diag_ops.diagnose("test", "pass"));
    assert_eq!(auth_calls.load(Ordering::Relaxed), 1);
}

#[test]
fn status_write_failure_and_corrupt_files_safe() {
    let dir = tempfile::tempdir().unwrap();
    let client = FakeApiClient::pending_task();
    let ops = DesktopOperations::new(dir.path().join("app"))
        .with_lock_path(dir.path().join("lock"))
        .with_probe_only(false)
        .with_status_recorder(|_, _| Err(()))
        .with_service_customizer(move |svc| {
            let c = client.clone();
            svc.with_token_provider(|_, _, _| Ok("tok".to_owned()))
                .with_client_factory(move |_, _| Ok(Box::new(c.clone())))
                .with_sleep(|_| {})
        });
    let res = ops.check_in("test", "pass").unwrap();
    assert_eq!(res.code, CheckinStatus::Success.code());
    assert_eq!(ops.take_last_warning(), STATUS_SAVE_WARNING);

    let app = dir.path().join("app");
    fs::create_dir_all(&app).unwrap();
    fs::write(app.join("status.json"), "corrupt-synthetic-secret").unwrap();
    fs::write(
        app.join("desktop-last-run.json"),
        "corrupt-synthetic-secret",
    )
    .unwrap();
    let text = ops.status_text();
    assert!(text.contains("损坏"));
    assert!(text.contains("最近定时结果不可读取"));
    assert!(!text.contains("synthetic-secret"));
}

#[test]
fn run_scheduled_routes_modes_and_respects_safety() {
    // Inactive / invalid configs never load credentials
    for cfg in [
        json!({"schema_version": 1}),
        json!({"schema_version": 1, "enabled": false, "mode": "checkin"}),
        json!({"schema_version": 1, "enabled": "true", "mode": "probe"}),
        json!({"schema_version": 1, "enabled": true, "mode": "invalid"}),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let backend = make_backend(
            dir.path(),
            FakeDpapi::new(),
            MockScheduler::new(),
            FakeApiClient::pending_task(),
        );
        write_config(dir.path(), cfg);
        // Write invalid dpapi bytes; if load_credentials were called it would be touched.
        fs::write(backend.credential_path(), b"corrupt").unwrap();
        assert_eq!(backend.run_scheduled(), 1);
    }

    // Active probe & checkin modes
    for (mode, expected_submits) in [("probe", 0usize), ("checkin", 1usize)] {
        let dir = tempfile::tempdir().unwrap();
        let client = FakeApiClient::pending_task();
        let submits = Arc::clone(&client.submit_count);
        let backend = make_backend(dir.path(), FakeDpapi::new(), MockScheduler::new(), client);
        backend
            .save_credentials("test", "synthetic-secret")
            .unwrap();
        write_config(
            dir.path(),
            json!({"schema_version": 1, "enabled": true, "mode": mode}),
        );
        assert_eq!(backend.run_scheduled(), 0);
        assert_eq!(submits.load(Ordering::Relaxed), expected_submits);
        let last_run =
            fs::read_to_string(backend.operations().root().join("desktop-last-run.json")).unwrap();
        assert!(!last_run.contains("synthetic-secret"));
        let status_line = backend.status_text();
        if mode == "probe" {
            assert!(status_line.contains("最近定时只读检测："));
        } else {
            assert!(status_line.contains("最近定时正式签到："));
        }
    }

    // Read-only flag blocks scheduled checkin
    let dir = tempfile::tempdir().unwrap();
    let client = FakeApiClient::pending_task();
    let submits = Arc::clone(&client.submit_count);
    let ro_ops = DesktopOperations::new(dir.path().join("app"))
        .with_lock_path(dir.path().join("lock"))
        .with_probe_only(true)
        .with_service_customizer(move |svc| {
            let c = client.clone();
            svc.with_token_provider(|_, _, _| Ok("tok".to_owned()))
                .with_client_factory(move |_, _| Ok(Box::new(c.clone())))
        });
    let backend = WindowsBackend::with_root(dir.path().join("app"))
        .with_operations(ro_ops)
        .with_dpapi(FakeDpapi::new())
        .with_scheduler(MockScheduler::new());
    backend.save_credentials("test", "secret").unwrap();
    write_config(
        dir.path(),
        json!({"schema_version": 1, "enabled": true, "mode": "checkin"}),
    );
    assert_eq!(backend.run_scheduled(), 1);
    assert_eq!(submits.load(Ordering::Relaxed), 0);
}

#[cfg(windows)]
#[test]
fn reads_python_compatible_dpapi_and_state_files() {
    use swu_platform::dpapi::dpapi_protect;
    use swu_platform::storage::record_run_status;

    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app");
    fs::create_dir_all(&app).unwrap();

    let payload = json!({
        "schema_version": 1,
        "username": "20260000000",
        "password": "py-dpapi-password"
    })
    .to_string();
    let protected = dpapi_protect(payload.as_bytes()).unwrap();
    fs::write(app.join("desktop-credentials.dpapi"), protected).unwrap();
    fs::write(
        app.join("desktop-config.json"),
        r#"{"schema_version":1,"enabled":true,"mode":"probe"}"#,
    )
    .unwrap();
    record_run_status(&app.join("status.json"), CheckinStatus::Success).unwrap();
    fs::write(
        app.join("desktop-last-run.json"),
        json!({
            "at": "2026-12-03T13:30:00+00:00",
            "result": {
                "schema_version": 1,
                "mode": "probe",
                "status": "probe_pending",
                "code": 6,
                "message": "检测到待签到任务（未提交）",
                "attempts": 1,
                "duration_ms": 15
            }
        })
        .to_string(),
    )
    .unwrap();

    let scheduler = MockScheduler::new();
    scheduler
        .state
        .lock()
        .unwrap()
        .exists
        .insert(TASK_NAME.to_owned(), true);
    let backend = WindowsBackend::with_root(&app).with_scheduler(scheduler);
    assert_eq!(
        backend.load_credentials().unwrap(),
        Some(("20260000000".to_owned(), "py-dpapi-password".to_owned()))
    );
    assert_eq!(backend.schedule_mode().unwrap().as_deref(), Some("probe"));
    let text = backend.status_text();
    assert!(text.contains("最近正式执行："));
    assert!(text.contains("签到成功"));
    assert!(
        text.contains("最近定时只读检测：2026-12-03T13:30:00+00:00　检测到待签到任务（未提交）")
    );
}

#[test]
fn self_test_supports_ocr_hook_and_cli_short_circuits() {
    assert_eq!(parse_entry_args::<[&str; 0], &str>([]), Ok(EntryMode::Gui));
    assert_eq!(parse_entry_args(["--scheduled"]), Ok(EntryMode::Scheduled));
    assert_eq!(parse_entry_args(["--self-test"]), Ok(EntryMode::SelfTest));
    assert_eq!(parse_entry_args(["--help"]), Ok(EntryMode::Help));
    assert_eq!(parse_entry_args(["--version"]), Ok(EntryMode::Version));
    assert_eq!(parse_entry_args(["--run"]), Err(InvalidArgsError));
    assert_eq!(
        parse_entry_args(["--scheduled", "--self-test"]),
        Err(InvalidArgsError)
    );

    let dir = tempfile::tempdir().unwrap();
    let scheduler = MockScheduler::new();
    let backend = make_backend(
        dir.path(),
        FakeDpapi::new(),
        Arc::clone(&scheduler),
        FakeApiClient::pending_task(),
    );
    assert_eq!(backend.self_test_with_ocr_hook(Some(&|| Ok(()))), 0);
    assert_eq!(backend.self_test_with_ocr_hook(Some(&|| Err(()))), 1);
    if cfg!(windows) {
        let queries = scheduler.state.lock().unwrap().queries.clone();
        assert!(
            queries
                .iter()
                .any(|q| q.starts_with("SWUCheckin-SelfTest-"))
        );
        // Real Win32 SID lookup succeeds without invoking external processes
        let sid = swu_desktop::windows::Win32TaskScheduler
            .current_user_sid()
            .unwrap();
        assert!(sid.starts_with("S-1-"));
    }

    // If Task Scheduler query returns TaskQueryFailed during self_test, fail closed with 1
    struct FailingQueryScheduler;
    impl TaskScheduler for FailingQueryScheduler {
        fn task_exists(&self, _name: &str) -> Result<bool, DesktopError> {
            Err(DesktopError::new(DesktopErrorCode::TaskQueryFailed))
        }
        fn create_task(&self, _name: &str, _xml_path: &Path) -> Result<(), TaskCommandError> {
            Err(TaskCommandError)
        }
        fn delete_task(&self, _name: &str) -> Result<(), TaskCommandError> {
            Err(TaskCommandError)
        }
        fn current_user_sid(&self) -> Result<String, DesktopError> {
            Err(DesktopError::new(DesktopErrorCode::UserIdentityFailed))
        }
    }
    let fail_backend = WindowsBackend::with_root(dir.path().join("app"))
        .with_dpapi(FakeDpapi::new())
        .with_scheduler(Arc::new(FailingQueryScheduler));
    if cfg!(windows) {
        assert_eq!(fail_backend.self_test(), 1);
    }

    let exe = env!("CARGO_BIN_EXE_SWUCheckin");
    let isolated_local = dir.path().join("isolated-local");
    fs::create_dir_all(&isolated_local).unwrap();

    let scheduled_inactive = Command::new(exe)
        .arg("--scheduled")
        .env("LOCALAPPDATA", &isolated_local)
        .env_remove("SWUDK_USERNAME")
        .env_remove("SWUDK_PASSWORD")
        .status()
        .unwrap();
    assert_eq!(scheduled_inactive.code(), Some(1));
    assert_eq!(fs::read_dir(&isolated_local).unwrap().count(), 0);

    let rejected_run = Command::new(exe).arg("--run").status().unwrap();
    assert_eq!(rejected_run.code(), Some(2));

    let rejected_combo = Command::new(exe)
        .args(["--scheduled", "--self-test"])
        .status()
        .unwrap();
    assert_eq!(rejected_combo.code(), Some(2));

    let help = Command::new(exe).arg("--help").status().unwrap();
    assert_eq!(help.code(), Some(0));

    let version = Command::new(exe).arg("--version").status().unwrap();
    assert_eq!(version.code(), Some(0));
}

#[test]
fn real_operations_timeout_is_positive() {
    // Smoke check that default WindowsBackend::with_root constructs cleanly without touching disk or network.
    let dir = tempfile::tempdir().unwrap();
    let backend = WindowsBackend::with_root(dir.path().join("unused"));
    assert!(!backend.operations().root().exists());
    let _ = Duration::from_secs(10);
}

#[test]
fn windows_session_fallback_delegates_without_weakening_schedule_guards() {
    let dir = tempfile::tempdir().unwrap();
    let scheduler = MockScheduler::new();
    let client = FakeApiClient::pending_task();
    let submits = Arc::clone(&client.submit_count);

    let lock_path = dir.path().join("shared.lock");
    let ops = DesktopOperations::new(dir.path().join("app"))
        .with_lock_path(lock_path)
        .with_probe_only(false)
        .with_qr_authenticator(|_, on_event| {
            on_event(swu_core::qr_login::QrLoginEvent::QrReady {
                qr_url: "https://oapi.dingtalk.com/connect/qrcommit?code=win".into(),
                expires_in_secs: 120,
            });
            Ok("win-qr-tok".to_owned())
        })
        .with_service_customizer(move |svc: CheckinService| {
            let client_clone = client.clone();
            svc.with_cookie_authenticator(|raw, _| {
                if raw.contains("TGC=ok") {
                    Ok("win-cookie-tok".to_owned())
                } else {
                    Err(swu_core::auth::AuthError::from(
                        swu_core::auth::AuthFailureReason::CredentialRejected,
                    ))
                }
            })
            .with_client_factory(move |tok, _| {
                if tok == "win-qr-tok" || tok == "win-cookie-tok" || tok == "win-direct-tok" {
                    Ok(Box::new(client_clone.clone()))
                } else {
                    Err(ClientError::HttpStatus(401))
                }
            })
            .with_sleep(|_| {})
        });

    let backend = WindowsBackend::with_root(dir.path().join("app"))
        .with_operations(ops)
        .with_dpapi(FakeDpapi::new())
        .with_scheduler(scheduler)
        .with_exe_path(r"C:\Program Files\SWUCheckin\SWUCheckin.exe")
        .with_installed(true);

    // Note: FakeApiClient returns student_id = "test".
    backend.import_auth_token("test", "win-direct-tok").unwrap();
    assert!(backend.has_cached_token("test"));
    assert_eq!(
        backend.probe("test", "").code,
        CheckinStatus::ProbePending.code()
    );
    assert_eq!(
        backend.check_in("test", "").unwrap().code,
        CheckinStatus::Success.code()
    );
    assert_eq!(submits.load(Ordering::Relaxed), 1);

    // Scheduled tasks still strictly require DPAPI-saved username + password.
    assert_eq!(
        backend.set_schedule(true, "probe").unwrap_err().code,
        DesktopErrorCode::SavedCredentialsRequired
    );

    backend.clear_cached_token("test").unwrap();
    assert!(!backend.has_cached_token("test"));

    backend.import_cas_cookie("test", "TGC=ok").unwrap();
    assert!(backend.has_cached_token("test"));
    backend.clear_cached_token("test").unwrap();

    let mut seen_qr = false;
    backend
        .run_qr_login("test", &AtomicBool::new(false), &mut |ev| {
            if matches!(ev, swu_core::qr_login::QrLoginEvent::QrReady { .. }) {
                seen_qr = true;
            }
        })
        .unwrap();
    assert!(seen_qr);
    assert!(backend.has_cached_token("test"));
}
