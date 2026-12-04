use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use serde_json::{Value, json};
use swu_core::api_models::{DormitoryInfo, JsonId, LeaveRecords, StudentProfile, Transition};
use swu_core::client::{ClientError, SwuApiClient};
use swu_core::models::{CheckinResult, RunMode};
use swu_core::service::{CheckinService, MemoryTokenStore, TokenStore};
use swu_core::status::CheckinStatus;
use swu_desktop::errors::{DesktopError, DesktopErrorCode};
use swu_desktop::macos::{CredentialStore, MacOSBackend, map_keychain_error};
use swu_desktop::operations::OperationError;
use swu_desktop::ui::{
    DesktopBackendApi, DesktopController, OperationFailure, OperationPayload, PlatformCapabilities,
    SAFE_ERROR, describe_outcome,
};
use swu_platform::keychain::{KeychainError, KeychainErrorCode};
use swu_platform::lock::RuntimeLock;

#[derive(Default)]
struct MockKeychainState {
    save_calls: usize,
    load_calls: usize,
    delete_calls: usize,
    stored: Option<(String, String)>,
    next_error: Option<KeychainErrorCode>,
}

#[derive(Default)]
struct MockKeychain {
    state: Mutex<MockKeychainState>,
}

impl MockKeychain {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn total_calls(&self) -> usize {
        let st = self.state.lock().unwrap();
        st.save_calls + st.load_calls + st.delete_calls
    }
}

impl CredentialStore for MockKeychain {
    fn save(&self, username: &str, password: &str) -> Result<(), KeychainError> {
        let mut st = self.state.lock().unwrap();
        st.save_calls += 1;
        if let Some(code) = st.next_error {
            return Err(KeychainError::new(code));
        }
        st.stored = Some((username.trim().to_owned(), password.to_owned()));
        Ok(())
    }

    fn load(&self) -> Result<Option<(String, String)>, KeychainError> {
        let mut st = self.state.lock().unwrap();
        st.load_calls += 1;
        if let Some(code) = st.next_error {
            return Err(KeychainError::new(code));
        }
        Ok(st.stored.clone())
    }

    fn delete(&self) -> Result<(), KeychainError> {
        let mut st = self.state.lock().unwrap();
        st.delete_calls += 1;
        if let Some(code) = st.next_error {
            return Err(KeychainError::new(code));
        }
        st.stored = None;
        Ok(())
    }
}

#[derive(Clone)]
struct FakeApiClient {
    submit_count: Arc<AtomicUsize>,
    checked_in: Arc<Mutex<bool>>,
}

impl FakeApiClient {
    fn pending_task() -> Self {
        Self {
            submit_count: Arc::new(AtomicUsize::new(0)),
            checked_in: Arc::new(Mutex::new(false)),
        }
    }
}

impl SwuApiClient for FakeApiClient {
    fn get_student_profile(&self) -> Result<StudentProfile, ClientError> {
        Ok(StudentProfile {
            student_id: "synthetic".to_owned(),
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
        Ok(json!({ "code": 200 }))
    }
}

#[test]
fn macos_never_touches_keychain_on_init_or_self_test() {
    let dir = tempfile::tempdir().unwrap();
    let keychain = MockKeychain::new();
    let backend = MacOSBackend::with_root_and_keychain(
        dir.path().join("app"),
        Arc::clone(&keychain) as Arc<_>,
    );
    assert_eq!(keychain.total_calls(), 0);
    assert!(!backend.operations().root().exists());

    assert_eq!(backend.self_test(), 0);
    assert_eq!(backend.self_test_with_ocr_hook(Some(&|| Ok(()))), 0);
    assert_eq!(backend.self_test_with_ocr_hook(Some(&|| Err(()))), 1);
    assert_eq!(keychain.total_calls(), 0);
    assert!(!backend.operations().root().exists());
}

#[test]
fn macos_rejects_scheduled_flag_and_schedule_mutations() {
    let dir = tempfile::tempdir().unwrap();
    let keychain = MockKeychain::new();
    let backend = MacOSBackend::with_root_and_keychain(
        dir.path().join("app"),
        Arc::clone(&keychain) as Arc<_>,
    );
    assert_eq!(backend.run_scheduled(), 1);
    assert_eq!(keychain.total_calls(), 0);
    assert_eq!(backend.schedule_mode().unwrap(), None);
    assert_eq!(
        backend.set_schedule(true, "probe").unwrap_err().code,
        DesktopErrorCode::TaskWindowsRequired
    );
}

#[test]
fn macos_tokens_stay_in_memory_and_clear_on_save_or_delete() {
    let dir = tempfile::tempdir().unwrap();
    let keychain = MockKeychain::new();
    let backend = MacOSBackend::with_root_and_keychain(
        dir.path().join("app"),
        Arc::clone(&keychain) as Arc<_>,
    );

    backend
        .tokens()
        .save("synthetic", "secret-token", "123")
        .unwrap();
    assert_eq!(
        backend.tokens().get("synthetic").unwrap().unwrap().token,
        "secret-token"
    );
    assert!(backend.tokens().get("other").unwrap().is_none());
    assert!(
        MemoryTokenStore::default()
            .get("synthetic")
            .unwrap()
            .is_none()
    );
    assert!(!backend.operations().root().exists());

    backend.save_credentials("synthetic", "password").unwrap();
    assert_eq!(keychain.state.lock().unwrap().save_calls, 1);
    assert!(backend.tokens().get("synthetic").unwrap().is_none());

    assert_eq!(
        backend.load_credentials().unwrap(),
        Some(("synthetic".to_owned(), "password".to_owned()))
    );

    backend
        .tokens()
        .save("synthetic", "secret-token", "123")
        .unwrap();
    backend.delete_credentials().unwrap();
    assert_eq!(keychain.state.lock().unwrap().delete_calls, 1);
    assert!(backend.tokens().get("synthetic").unwrap().is_none());
    assert!(!backend.operations().root().exists());

    // Empty credentials rejected before calling Keychain
    assert_eq!(
        backend.save_credentials("  ", "secret").unwrap_err().code,
        DesktopErrorCode::CredentialsEmpty
    );
    assert_eq!(keychain.state.lock().unwrap().save_calls, 1);
}

#[test]
fn macos_keychain_errors_map_to_closed_desktop_codes() {
    let all_codes = [
        (
            KeychainErrorCode::MacosRequired,
            DesktopErrorCode::MacosRequired,
        ),
        (
            KeychainErrorCode::Unavailable,
            DesktopErrorCode::KeychainUnavailable,
        ),
        (
            KeychainErrorCode::Cancelled,
            DesktopErrorCode::KeychainCancelled,
        ),
        (KeychainErrorCode::Locked, DesktopErrorCode::KeychainLocked),
        (
            KeychainErrorCode::AccessDenied,
            DesktopErrorCode::KeychainAccessDenied,
        ),
        (
            KeychainErrorCode::InvalidData,
            DesktopErrorCode::KeychainInvalidData,
        ),
        (
            KeychainErrorCode::OperationFailed,
            DesktopErrorCode::KeychainOperationFailed,
        ),
    ];

    for (kc_code, expected_desktop) in all_codes {
        assert_eq!(map_keychain_error(kc_code), expected_desktop);
        let dir = tempfile::tempdir().unwrap();
        let keychain = MockKeychain::new();
        keychain.state.lock().unwrap().next_error = Some(kc_code);
        let backend = MacOSBackend::with_root_and_keychain(
            dir.path().join("app"),
            Arc::clone(&keychain) as Arc<_>,
        );

        assert_eq!(
            backend.save_credentials("user", "secret").unwrap_err().code,
            expected_desktop
        );
        assert_eq!(
            backend.load_credentials().unwrap_err().code,
            expected_desktop
        );
        assert_eq!(
            backend.delete_credentials().unwrap_err().code,
            expected_desktop
        );
        assert!(!backend.operations().root().exists());
    }
}

#[test]
fn macos_formal_checkin_uses_lock_and_memory_tokens_without_keychain() {
    let dir = tempfile::tempdir().unwrap();
    let keychain = MockKeychain::new();
    let client = FakeApiClient::pending_task();
    let submits = Arc::clone(&client.submit_count);
    let lock_path = dir.path().join("shared.lock");

    let backend = MacOSBackend::with_root_and_keychain(
        dir.path().join("app"),
        Arc::clone(&keychain) as Arc<_>,
    )
    .with_operations_transform(|ops, _tokens| {
        let c1 = client.clone();
        ops.with_lock_path(&lock_path)
            .with_probe_only(false)
            .with_service_customizer(move |svc: CheckinService| {
                let c2 = c1.clone();
                svc.with_token_provider(|_, _, _| Ok("mem-tok".to_owned()))
                    .with_client_factory(move |_, _| Ok(Box::new(c2.clone())))
                    .with_sleep(|_| {})
            })
    });

    let probe = backend.probe("synthetic", "password");
    assert_eq!(probe.mode, RunMode::Probe);
    assert_eq!(probe.code, CheckinStatus::ProbePending.code());
    assert_eq!(submits.load(Ordering::Relaxed), 0);
    assert!(!backend.operations().root().exists());

    let guard = RuntimeLock::acquire(&lock_path).unwrap().unwrap();
    assert_eq!(
        backend.check_in("synthetic", "password").unwrap_err(),
        OperationError::LockBusy
    );
    assert_eq!(submits.load(Ordering::Relaxed), 0);
    drop(guard);

    let res = backend.check_in("synthetic", "password").unwrap();
    assert_eq!(res.code, CheckinStatus::Success.code());
    assert_eq!(submits.load(Ordering::Relaxed), 1);
    assert_eq!(keychain.total_calls(), 0);
    assert!(!dir.path().join("app").join("auth-token-cache").exists());

    // Readonly switch blocks formal check-in on macOS too
    let ro_backend = MacOSBackend::with_root_and_keychain(
        dir.path().join("app2"),
        Arc::clone(&keychain) as Arc<_>,
    )
    .with_operations_transform(|ops, _| ops.with_probe_only(true));
    assert_eq!(
        ro_backend.check_in("synthetic", "password").unwrap_err(),
        OperationError::Desktop(DesktopError::new(DesktopErrorCode::ReadonlyEnabled))
    );
}

#[test]
fn desktop_controller_rejects_overlap_sanitizes_panics_and_describes_safely() {
    let controller = DesktopController::new();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();

    assert!(controller.start_with_dispatcher(
        move || {
            entered_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            Ok(OperationPayload::Message("完成".to_owned()))
        },
        move |outcome, busy| {
            busy.store(false, Ordering::Release);
            done_tx.send(outcome).unwrap();
            Ok(())
        }
    ));
    entered_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(controller.is_busy());

    let rejected_flag = Arc::new(AtomicBool::new(false));
    let rejected_clone = Arc::clone(&rejected_flag);
    assert!(!controller.start_with_dispatcher(
        move || {
            rejected_clone.store(true, Ordering::Release);
            Ok(OperationPayload::Message("nope".to_owned()))
        },
        |_, _| Ok(())
    ));
    assert!(!rejected_flag.load(Ordering::Acquire));

    release_tx.send(()).unwrap();
    let outcome = done_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(!controller.is_busy());
    assert_eq!(outcome, Ok(OperationPayload::Message("完成".to_owned())));

    // Panicking operation is sanitized to SAFE_ERROR and never leaks secret
    let (panic_tx, panic_rx) = mpsc::channel();
    assert!(controller.start_with_dispatcher(
        || -> Result<OperationPayload, OperationFailure> {
            panic!("token=DO_NOT_PRINT_SECRET");
        },
        move |outcome, busy| {
            busy.store(false, Ordering::Release);
            panic_tx.send(outcome).unwrap();
            Ok(())
        }
    ));
    let panic_outcome = panic_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(
        panic_outcome,
        Err(OperationFailure::FixedMessage(SAFE_ERROR))
    );
    let rendered = describe_outcome(&panic_outcome);
    assert_eq!(rendered, SAFE_ERROR);
    assert!(!rendered.contains("DO_NOT_PRINT_SECRET"));

    // Credentials never rendered in result descriptions
    let loaded = Ok(OperationPayload::LoadedCredentials(Some((
        "secret-user".to_owned(),
        "secret-password".to_owned(),
    ))));
    let desc = describe_outcome(&loaded);
    assert!(!desc.contains("secret-user"));
    assert!(!desc.contains("secret-password"));

    let probe = Ok(OperationPayload::Checkin(
        CheckinResult::from_status(CheckinStatus::ProbePending, 1, 5, RunMode::Probe).unwrap(),
    ));
    assert_eq!(
        describe_outcome(&probe),
        "只读检测结果：检测到待签到任务（未提交）（尝试 1 次，用时 5 毫秒）"
    );

    let caps = PlatformCapabilities::macos();
    assert!(!caps.scheduling);
    assert!(caps.explicit_credentials);
    let win_caps = PlatformCapabilities::windows();
    assert!(win_caps.scheduling);
    assert!(!win_caps.explicit_credentials);
}
