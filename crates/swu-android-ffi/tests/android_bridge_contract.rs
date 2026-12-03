use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use swu_android_ffi::{
    AndroidCheckinClient, BridgeError, CaptchaBroker, auth_reason_code, run_environment_probe,
};
use swu_core::api_models::{DormitoryInfo, JsonId, LeaveRecords, StudentProfile, Transition};
use swu_core::auth::AuthFailureReason;
use swu_core::client::{ClientError, SwuApiClient};
use swu_platform::lock::RuntimeLock;

struct TestBroker {
    cancelled: AtomicBool,
    reply: Mutex<Option<String>>,
    seen_images: Mutex<Vec<Vec<u8>>>,
}

impl TestBroker {
    fn new(reply: Option<&str>) -> Arc<Self> {
        Arc::new(Self {
            cancelled: AtomicBool::new(false),
            reply: Mutex::new(reply.map(str::to_owned)),
            seen_images: Mutex::new(Vec::new()),
        })
    }
}

struct BrokerHandle(Arc<TestBroker>);

impl CaptchaBroker for BrokerHandle {
    fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::SeqCst)
    }

    fn request(&self, image_bytes: Vec<u8>) -> Option<String> {
        self.0.seen_images.lock().unwrap().push(image_bytes);
        self.0.reply.lock().unwrap().clone()
    }
}

struct MockApiState {
    submissions: AtomicU32,
    checked: AtomicBool,
    student_id: Mutex<String>,
    no_task: AtomicBool,
    cancel_on_dorm: Option<Arc<TestBroker>>,
    panic_on_profile: AtomicBool,
}

impl MockApiState {
    fn new(student_id: &str) -> Arc<Self> {
        Arc::new(Self {
            submissions: AtomicU32::new(0),
            checked: AtomicBool::new(false),
            student_id: Mutex::new(student_id.to_owned()),
            no_task: AtomicBool::new(false),
            cancel_on_dorm: None,
            panic_on_profile: AtomicBool::new(false),
        })
    }
}

struct MockSwuApiClient {
    state: Arc<MockApiState>,
}

impl SwuApiClient for MockSwuApiClient {
    fn get_student_profile(&self) -> Result<StudentProfile, ClientError> {
        if self.state.panic_on_profile.load(Ordering::SeqCst) {
            panic!("synthetic-password bearer-sensitive-token https://private.example");
        }
        Ok(StudentProfile {
            student_id: self.state.student_id.lock().unwrap().clone(),
        })
    }

    fn get_dormitory_info(&self) -> Result<DormitoryInfo, ClientError> {
        if let Some(broker) = &self.state.cancel_on_dorm {
            broker.cancelled.store(true, Ordering::SeqCst);
        }
        Ok(DormitoryInfo {
            latitude: 29.8,
            longitude: 106.4,
            building: "synthetic-building".to_owned(),
            room: "synthetic-room".to_owned(),
        })
    }

    fn get_transition(&self) -> Result<Option<Transition>, ClientError> {
        if self.state.no_task.load(Ordering::SeqCst) {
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

fn parse_json(raw: &str) -> Value {
    serde_json::from_str(raw).expect("bridge must always return valid JSON")
}

#[test]
fn constructor_rejects_relative_or_empty_lock_paths_without_echoing() {
    for invalid in ["", "   ", "relative.lock", "relative/dir/manual.lock"] {
        let broker = TestBroker::new(Some("Ab12"));
        let err = match AndroidCheckinClient::new(Box::new(BrokerHandle(broker)), invalid.into()) {
            Ok(_) => panic!("expected invalid lock path error for {invalid:?}"),
            Err(err) => err,
        };
        assert_eq!(err, BridgeError::InvalidLockPath);
        assert_eq!(err.to_string(), "absolute lock path required");
    }
}

#[test]
fn input_validation_and_confirmation_gate_fail_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let lock = tmp
        .path()
        .join("manual.lock")
        .to_string_lossy()
        .into_owned();
    let broker = TestBroker::new(Some("Ab12"));
    let api_state = MockApiState::new("synthetic-user");
    let state_clone = Arc::clone(&api_state);
    let client = AndroidCheckinClient::with_providers_for_test(
        Box::new(BrokerHandle(Arc::clone(&broker))),
        lock,
        |_u, _p, _t, _b| Ok("tok".to_owned()),
        move |_tok, _t| {
            Ok(Box::new(MockSwuApiClient {
                state: Arc::clone(&state_clone),
            }))
        },
    )
    .unwrap();

    assert_eq!(
        parse_json(&client.run("submit".into(), "user".into(), "pass".into(), true)),
        json!({"schema_version": 1, "error": "invalid_operation"})
    );
    for (u, p) in [
        ("", "pass"),
        ("   ", "pass"),
        ("user", ""),
        (&"a".repeat(129), "pass"),
        ("user", &"b".repeat(1025)),
    ] {
        assert_eq!(
            parse_json(&client.run("probe".into(), u.into(), p.into(), false)),
            json!({"schema_version": 1, "error": "invalid_credentials"})
        );
    }
    assert_eq!(
        parse_json(&client.run(
            "checkin".into(),
            "synthetic-user".into(),
            "secret".into(),
            false
        )),
        json!({"schema_version": 1, "error": "confirmation_required"})
    );
    broker.cancelled.store(true, Ordering::SeqCst);
    assert_eq!(
        parse_json(&client.run(
            "probe".into(),
            "synthetic-user".into(),
            "secret".into(),
            false
        )),
        json!({"schema_version": 1, "error": "cancelled"})
    );
    assert_eq!(api_state.submissions.load(Ordering::SeqCst), 0);
}

#[test]
fn guarded_client_cancels_after_read_before_submit_and_maps_auth_reasons() {
    let tmp = tempfile::tempdir().unwrap();
    let lock_path = tmp.path().join("manual.lock");
    let lock_str = lock_path.to_string_lossy().into_owned();
    let broker = TestBroker::new(Some("Ab12"));
    let mut api_state = MockApiState::new("synthetic-user");
    Arc::get_mut(&mut api_state).unwrap().cancel_on_dorm = Some(Arc::clone(&broker));
    let state_clone = Arc::clone(&api_state);
    let auth_calls = Arc::new(AtomicU32::new(0));
    let auth_calls_clone = Arc::clone(&auth_calls);

    let client = AndroidCheckinClient::with_providers_for_test(
        Box::new(BrokerHandle(Arc::clone(&broker))),
        lock_str.clone(),
        move |_u, p, _t, _b| {
            auth_calls_clone.fetch_add(1, Ordering::SeqCst);
            if p == "wrong" {
                Err(AuthFailureReason::CredentialRejected.into())
            } else {
                Ok("synthetic-token".to_owned())
            }
        },
        move |_tok, _t| {
            Ok(Box::new(MockSwuApiClient {
                state: Arc::clone(&state_clone),
            }))
        },
    )
    .unwrap();

    // Cancel flips during get_dormitory_info -> submit_checkin_form is blocked with 0 submissions.
    let res = parse_json(&client.run(
        "checkin".into(),
        "synthetic-user".into(),
        "secret".into(),
        true,
    ));
    assert_eq!(res, json!({"schema_version": 1, "error": "cancelled"}));
    assert_eq!(api_state.submissions.load(Ordering::SeqCst), 0);

    // Reset cancel, remove cancel_on_dorm, test lock busy and panic redaction.
    broker.cancelled.store(false, Ordering::SeqCst);
    {
        let _held = RuntimeLock::acquire(&lock_path).unwrap().unwrap();
        assert_eq!(
            parse_json(&client.run(
                "probe".into(),
                "synthetic-user".into(),
                "secret".into(),
                false
            )),
            json!({"schema_version": 1, "error": "busy"})
        );
    }

    // Wrong password clears cached token and triggers re-authentication.
    assert_eq!(auth_calls.load(Ordering::SeqCst), 1);
    let failed = parse_json(&client.run(
        "probe".into(),
        "synthetic-user".into(),
        "wrong".into(),
        false,
    ));
    assert_eq!(failed["status"], "login_failed");
    assert_eq!(auth_calls.load(Ordering::SeqCst), 2);

    // Panic in backend never leaks secret string across FFI.
    api_state.panic_on_profile.store(true, Ordering::SeqCst);
    let panic_res = parse_json(&client.run(
        "probe".into(),
        "synthetic-user".into(),
        "secret".into(),
        false,
    ));
    assert_eq!(
        panic_res,
        json!({"schema_version": 1, "error": "operation_failed"})
    );

    // All 8 AuthFailureReason variants map identically to Python's snake_case values.
    assert_eq!(
        [
            auth_reason_code(AuthFailureReason::CredentialRejected),
            auth_reason_code(AuthFailureReason::CaptchaFailed),
            auth_reason_code(AuthFailureReason::NetworkError),
            auth_reason_code(AuthFailureReason::LoginPageChanged),
            auth_reason_code(AuthFailureReason::OAuthFlowChanged),
            auth_reason_code(AuthFailureReason::TicketFailed),
            auth_reason_code(AuthFailureReason::TokenExchangeFailed),
            auth_reason_code(AuthFailureReason::Unknown),
        ],
        [
            "credential_rejected",
            "captcha_failed",
            "network_error",
            "login_page_changed",
            "oauth_flow_changed",
            "ticket_failed",
            "token_exchange_failed",
            "unknown",
        ]
    );
}

#[test]
fn environment_probe_checks_runtime_and_redacts_invalid_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let dir_str = tmp.path().to_string_lossy().into_owned();
    let report = parse_json(&run_environment_probe(dir_str.clone(), false));
    assert_eq!(report["passed"], true);
    for key in [
        "core_ready",
        "ocr_not_loaded",
        "timezone",
        "private_storage",
        "formal_lock_contention",
        "formal_lock_released",
        "tls_verification",
    ] {
        assert_eq!(report[key], true, "expected {key} to be true: {report}");
    }
    assert_eq!(report["https"], "not_run");
    assert!(!report.to_string().contains(&dir_str));

    let bad = parse_json(&run_environment_probe("relative-secret-dir".into(), false));
    assert_eq!(bad["passed"], false);
    assert_eq!(bad["unexpected_failure"], true);
    assert!(!bad.to_string().contains("relative-secret-dir"));

    let missing = tmp
        .path()
        .join("missing-subdir")
        .to_string_lossy()
        .into_owned();
    let bad_missing = parse_json(&run_environment_probe(missing.clone(), false));
    assert_eq!(bad_missing["passed"], false);
    assert_eq!(bad_missing["unexpected_failure"], true);
    assert!(!bad_missing.to_string().contains(&missing));
}

#[cfg(feature = "synthetic-test")]
mod synthetic_contract {
    use super::*;
    use swu_android_ffi::{debug_lock_hold, debug_lock_release, debug_lock_try_once};

    #[test]
    fn synthetic_client_exercises_oauth_captcha_bytes_and_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let lock_path = tmp.path().join("manual.lock");
        let broker = TestBroker::new(Some("Ab12"));
        let client = AndroidCheckinClient::new_synthetic(
            Box::new(BrokerHandle(Arc::clone(&broker))),
            lock_path.to_string_lossy().into_owned(),
        )
        .unwrap();

        let probe = parse_json(&client.run(
            "probe".into(),
            "synthetic-user".into(),
            "synthetic-password".into(),
            false,
        ));
        assert_eq!(probe["status"], "probe_pending");
        assert_eq!(client.synthetic_submissions(), 0);
        assert!(client.synthetic_has_cached_token("synthetic-user".into()));
        let seen = broker.seen_images.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(seen[0].iter().any(|&b| b > 127));
        drop(seen);

        let diag = parse_json(&client.run(
            "diagnose".into(),
            "synthetic-user".into(),
            "synthetic-password".into(),
            false,
        ));
        assert_eq!(diag["mode"], "diagnose");
        assert!(
            diag["checks"]
                .as_object()
                .unwrap()
                .values()
                .all(|v| v == true)
        );
        assert_eq!(client.synthetic_submissions(), 0);

        let checkin = parse_json(&client.run(
            "checkin".into(),
            "synthetic-user".into(),
            "synthetic-password".into(),
            true,
        ));
        assert_eq!(checkin["status"], "success");
        assert_eq!(client.synthetic_submissions(), 1);

        let again = parse_json(&client.run(
            "checkin".into(),
            "synthetic-user".into(),
            "synthetic-password".into(),
            true,
        ));
        assert_eq!(again["status"], "already_checked_in");
        assert_eq!(client.synthetic_submissions(), 1);

        // Changing password clears cached token and fails closed.
        let changed = parse_json(&client.run(
            "probe".into(),
            "synthetic-user".into(),
            "different-password".into(),
            false,
        ));
        assert_eq!(
            changed,
            json!({"schema_version": 1, "error": "operation_failed"})
        );
        assert!(!client.synthetic_has_cached_token("synthetic-user".into()));

        // Student ID mismatch fails closed with data_error.
        client.synthetic_set_student("different-student".into());
        let mismatch = parse_json(&client.run(
            "checkin".into(),
            "synthetic-user".into(),
            "synthetic-password".into(),
            true,
        ));
        assert_eq!(mismatch["status"], "data_error");
        assert_eq!(client.synthetic_submissions(), 1);

        // Unexpected backend failure never leaks details.
        client.synthetic_set_student("synthetic-user".into());
        client.synthetic_set_unexpected_failure(true);
        let unexpected = parse_json(&client.run(
            "probe".into(),
            "synthetic-user".into(),
            "synthetic-password".into(),
            false,
        ));
        assert_eq!(
            unexpected,
            json!({"schema_version": 1, "error": "operation_failed"})
        );
    }

    #[test]
    fn debug_lock_helpers_enforce_mutual_exclusion() {
        let tmp = tempfile::tempdir().unwrap();
        let lock = tmp.path().join("probe.lock").to_string_lossy().into_owned();
        assert!(debug_lock_try_once(lock.clone()));
        assert!(debug_lock_hold(lock.clone()));
        assert!(!debug_lock_try_once(lock.clone()));
        assert!(!debug_lock_hold(lock.clone()));
        debug_lock_release();
        assert!(debug_lock_try_once(lock));
    }
}
