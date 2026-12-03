use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, FixedOffset};
use serde_json::{Value, json};
use swu_core::api_models::{
    CheckinSubmission, DormitoryInfo, JsonId, LeaveRecords, PendingTransition, StudentProfile,
    Transition,
};
use swu_core::auth::{AuthError, AuthFailureReason};
use swu_core::client::{ClientError, SwuApiClient};
use swu_core::models::RunMode;
use swu_core::service::{
    CachedToken, CheckinService, DoctorReport, ImportTokenError, MemoryTokenStore, TokenStore,
    TokenStoreError, build_checkin_payload, business_response_succeeded,
};
use swu_core::status::CheckinStatus;

struct MockClientState {
    profile: Mutex<VecDeque<Result<StudentProfile, ClientError>>>,
    dormitory: Mutex<VecDeque<Result<DormitoryInfo, ClientError>>>,
    transition: Mutex<VecDeque<Result<Option<Transition>, ClientError>>>,
    leave: Mutex<VecDeque<Result<LeaveRecords, ClientError>>>,
    submit: Mutex<VecDeque<Result<Value, ClientError>>>,
    submit_calls: AtomicUsize,
}

impl MockClientState {
    fn pending_for(student_id: &str) -> Arc<Self> {
        let state = Arc::new(Self {
            profile: Mutex::new(VecDeque::new()),
            dormitory: Mutex::new(VecDeque::new()),
            transition: Mutex::new(VecDeque::new()),
            leave: Mutex::new(VecDeque::new()),
            submit: Mutex::new(VecDeque::new()),
            submit_calls: AtomicUsize::new(0),
        });
        for _ in 0..8 {
            state.profile.lock().unwrap().push_back(Ok(StudentProfile {
                student_id: student_id.to_owned(),
            }));
            state.dormitory.lock().unwrap().push_back(Ok(DormitoryInfo {
                latitude: 29.82,
                longitude: 106.42,
                building: "橘园三舍".into(),
                room: "301".into(),
            }));
            state
                .leave
                .lock()
                .unwrap()
                .push_back(Ok(LeaveRecords::default()));
        }
        state
            .transition
            .lock()
            .unwrap()
            .push_back(Ok(Some(Transition {
                record_id: Some(JsonId::Str("rec-1".into())),
                form_id: Some(JsonId::Str("form-1".into())),
                checkin_status: "未签到".into(),
            })));
        state
    }
}

struct MockClient(Arc<MockClientState>);

impl SwuApiClient for MockClient {
    fn get_student_profile(&self) -> Result<StudentProfile, ClientError> {
        self.0
            .profile
            .lock()
            .unwrap()
            .pop_front()
            .expect("profile queue empty")
    }

    fn get_dormitory_info(&self) -> Result<DormitoryInfo, ClientError> {
        self.0
            .dormitory
            .lock()
            .unwrap()
            .pop_front()
            .expect("dormitory queue empty")
    }

    fn get_transition(&self) -> Result<Option<Transition>, ClientError> {
        self.0
            .transition
            .lock()
            .unwrap()
            .pop_front()
            .expect("transition queue empty")
    }

    fn get_leave_record_set(&self) -> Result<LeaveRecords, ClientError> {
        self.0
            .leave
            .lock()
            .unwrap()
            .pop_front()
            .expect("leave queue empty")
    }

    fn submit_checkin_form(
        &self,
        _form_id: &JsonId,
        _payload: &Value,
    ) -> Result<Value, ClientError> {
        self.0.submit_calls.fetch_add(1, Ordering::SeqCst);
        self.0
            .submit
            .lock()
            .unwrap()
            .pop_front()
            .expect("submit queue empty")
    }
}

fn checked_in() -> Result<Option<Transition>, ClientError> {
    Ok(Some(Transition {
        record_id: Some(JsonId::Str("rec-1".into())),
        form_id: Some(JsonId::Str("form-1".into())),
        checkin_status: "已签到".into(),
    }))
}

fn pending() -> Result<Option<Transition>, ClientError> {
    Ok(Some(Transition {
        record_id: Some(JsonId::Str("rec-1".into())),
        form_id: Some(JsonId::Str("form-1".into())),
        checkin_status: "未签到".into(),
    }))
}

struct FailingSaveStore;

impl TokenStore for FailingSaveStore {
    fn get(&self, _username: &str) -> Result<Option<CachedToken>, TokenStoreError> {
        Ok(None)
    }
    fn save(
        &self,
        _username: &str,
        _token: &str,
        _student_id: &str,
    ) -> Result<(), TokenStoreError> {
        Err(TokenStoreError)
    }
    fn delete(&self, _username: &str) -> Result<(), TokenStoreError> {
        Ok(())
    }
}

#[test]
fn submit_timeout_triggers_four_confirms_and_never_resubmits() {
    let state = MockClientState::pending_for("20260000000");
    state
        .submit
        .lock()
        .unwrap()
        .push_back(Err(ClientError::Timeout));
    {
        let mut tr = state.transition.lock().unwrap();
        // Initial read is already queued as pending; next 3 confirm polls: pending, pending, checked_in.
        tr.push_back(pending());
        tr.push_back(pending());
        tr.push_back(checked_in());
    }

    let sleeps = Arc::new(Mutex::new(Vec::new()));
    let sleeps_ref = Arc::clone(&sleeps);
    let state_ref = Arc::clone(&state);

    let service = CheckinService::new()
        .with_token_provider(|_, _, _| Ok("fresh-token".into()))
        .with_client_factory(move |_, _| Ok(Box::new(MockClient(Arc::clone(&state_ref)))))
        .with_sleep(move |d| sleeps_ref.lock().unwrap().push(d));

    let result = service.run_checkin("20260000000", "password", 3, 8);
    assert_eq!(result.status, "success");
    assert_eq!(result.code, 1);
    assert_eq!(result.attempts, 1);
    assert_eq!(result.mode, RunMode::Checkin);
    assert_eq!(state.submit_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        *sleeps.lock().unwrap(),
        vec![Duration::from_millis(300), Duration::from_millis(600)]
    );
}

#[test]
fn submit_business_ok_without_confirm_returns_data_error() {
    let state = MockClientState::pending_for("20260000000");
    state
        .submit
        .lock()
        .unwrap()
        .push_back(Ok(json!({"code": 200})));
    {
        let mut tr = state.transition.lock().unwrap();
        for _ in 0..4 {
            tr.push_back(pending());
        }
    }

    let sleeps = Arc::new(Mutex::new(Vec::new()));
    let sleeps_ref = Arc::clone(&sleeps);
    let diags = Arc::new(Mutex::new(Vec::new()));
    let diags_ref = Arc::clone(&diags);
    let state_ref = Arc::clone(&state);

    let service = CheckinService::new()
        .with_token_provider(|_, _, _| Ok("tok".into()))
        .with_client_factory(move |_, _| Ok(Box::new(MockClient(Arc::clone(&state_ref)))))
        .with_sleep(move |d| sleeps_ref.lock().unwrap().push(d))
        .with_diagnostic(move |msg| diags_ref.lock().unwrap().push(msg.to_owned()));

    let result = service.run_checkin("20260000000", "password", 3, 8);
    assert_eq!(result.status, "data_error");
    assert_eq!(result.code, 4);
    assert_eq!(result.attempts, 1);
    assert_eq!(state.submit_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        *sleeps.lock().unwrap(),
        vec![
            Duration::from_millis(300),
            Duration::from_millis(600),
            Duration::from_millis(1000)
        ]
    );
    assert!(
        diags
            .lock()
            .unwrap()
            .iter()
            .any(|m| m == "签到失败（stage=confirm，服务端状态未确认）")
    );
}

#[test]
fn cached_session_401_recovers_once_in_checkin_but_not_probe() {
    // 1. Checkin recovers once on cached session 401 during leave read.
    {
        let store = Arc::new(MemoryTokenStore::default());
        store
            .save("20260000000", "stale-tok", "20260000000")
            .unwrap();

        let stale = MockClientState::pending_for("20260000000");
        stale.leave.lock().unwrap().clear();
        stale
            .leave
            .lock()
            .unwrap()
            .push_back(Err(ClientError::SessionExpired));

        let fresh = MockClientState::pending_for("20260000000");
        fresh
            .submit
            .lock()
            .unwrap()
            .push_back(Ok(json!({"code": 200})));
        fresh.transition.lock().unwrap().push_back(checked_in());

        let provider_calls = Arc::new(AtomicUsize::new(0));
        let provider_calls_ref = Arc::clone(&provider_calls);
        let stale_ref = Arc::clone(&stale);
        let fresh_ref = Arc::clone(&fresh);

        let service = CheckinService::new()
            .with_token_store(store.clone())
            .with_token_provider(move |_, _, _| {
                provider_calls_ref.fetch_add(1, Ordering::SeqCst);
                Ok("fresh-tok".into())
            })
            .with_client_factory(move |tok, _| {
                if tok == "stale-tok" {
                    Ok(Box::new(MockClient(Arc::clone(&stale_ref))))
                } else {
                    Ok(Box::new(MockClient(Arc::clone(&fresh_ref))))
                }
            })
            .with_sleep(|_| {});

        let result = service.run_checkin("20260000000", "password", 1, 8);
        assert_eq!(result.status, "success");
        assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
        assert_eq!(fresh.submit_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            store.get("20260000000").unwrap().unwrap().token,
            "fresh-tok"
        );
    }

    // 2. Probe must NOT recover on cached session 401 during leave read.
    {
        let store = Arc::new(MemoryTokenStore::default());
        store
            .save("20260000000", "stale-tok", "20260000000")
            .unwrap();

        let stale = MockClientState::pending_for("20260000000");
        stale.leave.lock().unwrap().clear();
        stale
            .leave
            .lock()
            .unwrap()
            .push_back(Err(ClientError::SessionExpired));

        let provider_calls = Arc::new(AtomicUsize::new(0));
        let provider_calls_ref = Arc::clone(&provider_calls);
        let diags = Arc::new(Mutex::new(Vec::new()));
        let diags_ref = Arc::clone(&diags);
        let stale_ref = Arc::clone(&stale);

        let service = CheckinService::new()
            .with_token_store(store)
            .with_token_provider(move |_, _, _| {
                provider_calls_ref.fetch_add(1, Ordering::SeqCst);
                Ok("must-not-run".into())
            })
            .with_client_factory(move |_, _| Ok(Box::new(MockClient(Arc::clone(&stale_ref)))))
            .with_diagnostic(move |m| diags_ref.lock().unwrap().push(m.to_owned()));

        let result = service.run_probe("20260000000", "password");
        assert_eq!(result.mode, RunMode::Probe);
        assert_eq!(result.status, "data_error");
        assert_eq!(result.attempts, 1);
        assert_eq!(provider_calls.load(Ordering::SeqCst), 0);
        assert_eq!(stale.submit_calls.load(Ordering::SeqCst), 0);
        assert!(
            diags
                .lock()
                .unwrap()
                .iter()
                .any(|m| m == "签到检测失败（stage=leave，认证会话失效）")
        );
    }
}

#[test]
fn outer_retry_only_on_no_task_or_pre_submit_transient() {
    // 1. Credential rejection -> 1 attempt, no sleep.
    {
        let sleeps = Arc::new(Mutex::new(Vec::new()));
        let sleeps_ref = Arc::clone(&sleeps);
        let service = CheckinService::new()
            .with_token_provider(|_, _, _| {
                Err(AuthError::from(AuthFailureReason::CredentialRejected))
            })
            .with_sleep(move |d| sleeps_ref.lock().unwrap().push(d));
        let res = service.run_checkin("20260000000", "bad", 3, 8);
        assert_eq!(res.status, "login_failed");
        assert_eq!(res.code, 3);
        assert_eq!(res.attempts, 1);
        assert!(sleeps.lock().unwrap().is_empty());
    }

    // 2. NoTask -> retries 3 times with 8s, 16s backoff.
    {
        let state = MockClientState::pending_for("20260000000");
        state.transition.lock().unwrap().clear();
        for _ in 0..3 {
            state.transition.lock().unwrap().push_back(Ok(None));
        }
        let sleeps = Arc::new(Mutex::new(Vec::new()));
        let sleeps_ref = Arc::clone(&sleeps);
        let state_ref = Arc::clone(&state);
        let service = CheckinService::new()
            .with_token_provider(|_, _, _| Ok("tok".into()))
            .with_client_factory(move |_, _| Ok(Box::new(MockClient(Arc::clone(&state_ref)))))
            .with_sleep(move |d| sleeps_ref.lock().unwrap().push(d));

        let res = service.run_checkin("20260000000", "pass", 3, 8);
        assert_eq!(res.status, "no_task");
        assert_eq!(res.code, 0);
        assert_eq!(res.attempts, 3);
        assert_eq!(
            *sleeps.lock().unwrap(),
            vec![Duration::from_secs(8), Duration::from_secs(16)]
        );
    }

    // 3. Pre-submit HTTP 503 -> retries with backoff + jitter.
    {
        let state = MockClientState::pending_for("20260000000");
        state.leave.lock().unwrap().clear();
        for _ in 0..3 {
            state
                .leave
                .lock()
                .unwrap()
                .push_back(Err(ClientError::HttpStatus(503)));
        }
        let sleeps = Arc::new(Mutex::new(Vec::new()));
        let sleeps_ref = Arc::clone(&sleeps);
        let state_ref = Arc::clone(&state);
        let service = CheckinService::new()
            .with_token_provider(|_, _, _| Ok("tok".into()))
            .with_client_factory(move |_, _| Ok(Box::new(MockClient(Arc::clone(&state_ref)))))
            .with_sleep(move |d| sleeps_ref.lock().unwrap().push(d))
            .with_retry_jitter(|_| Duration::from_millis(250));

        let res = service.run_checkin("20260000000", "pass", 3, 8);
        assert_eq!(res.status, "data_error");
        assert_eq!(res.attempts, 3);
        assert_eq!(
            *sleeps.lock().unwrap(),
            vec![Duration::from_millis(8250), Duration::from_millis(16250)]
        );
    }
}

#[test]
fn diagnostics_only_use_closed_categories_and_payload_matches_schema() {
    let state = MockClientState::pending_for("20260000000");
    state
        .submit
        .lock()
        .unwrap()
        .push_back(Ok(json!({"code": "SECRET_123", "message": "SECRET_BODY"})));
    for _ in 0..4 {
        state.transition.lock().unwrap().push_back(pending());
    }
    let diags = Arc::new(Mutex::new(Vec::new()));
    let diags_ref = Arc::clone(&diags);
    let state_ref = Arc::clone(&state);
    let service = CheckinService::new()
        .with_token_provider(|_, _, _| Ok("tok".into()))
        .with_client_factory(move |_, _| Ok(Box::new(MockClient(Arc::clone(&state_ref)))))
        .with_sleep(|_| {})
        .with_diagnostic(move |m| diags_ref.lock().unwrap().push(m.to_owned()));

    let res = service.run_checkin("20260000000", "pass", 1, 8);
    assert_eq!(res.status, "data_error");
    let joined = diags.lock().unwrap().join("\n");
    assert!(joined.contains("业务码已返回"));
    assert!(!joined.contains("SECRET_123"));
    assert!(!joined.contains("SECRET_BODY"));

    assert!(business_response_succeeded(&json!({"code": 200})));
    assert!(!business_response_succeeded(&json!({"code": "SECRET_123"})));

    let payload = build_checkin_payload(
        &CheckinSubmission {
            student: StudentProfile {
                student_id: "20260000000".into(),
            },
            dormitory: DormitoryInfo {
                latitude: 29.82,
                longitude: 106.42,
                building: "橘园三舍".into(),
                room: "301".into(),
            },
            transition: PendingTransition {
                record_id: JsonId::Int(101),
                form_id: JsonId::Str("form-9".into()),
            },
        },
        "2026-12-03",
        1_700_000_000_000,
    );
    assert_eq!(payload["id"], 101);
    assert_eq!(payload["formId"], "form-9");
    assert_eq!(payload["tsrq"], "2026-12-03");
    assert_eq!(payload["xh"], "20260000000");
    assert_eq!(payload["qdsj"], json!(["21:00", "23:30"]));
    assert_eq!(payload["qddz"]["time"], 1_700_000_000_000_i64);
    assert_eq!(payload["qddz"]["cityAdCode"], "023");
    assert_eq!(payload["qddz"]["districtAdCode"], "500109");
    assert_eq!(payload["qddz"]["tip"], "当前在签到范围内");
}

#[test]
fn supplied_auth_token_pr89_precedence_fallback_binding_and_import_contract() {
    // 1. Valid supplied token works without password and never mutates TokenStore.
    {
        let store = Arc::new(MemoryTokenStore::default());
        let state = MockClientState::pending_for("20260000000");
        state
            .submit
            .lock()
            .unwrap()
            .push_back(Ok(json!({"code": 200})));
        state.transition.lock().unwrap().push_back(checked_in());
        let state_ref = Arc::clone(&state);

        let service = CheckinService::new()
            .with_auth_token(Some("supplied-valid-tok".into()))
            .with_token_store(store.clone())
            .with_token_provider(|_, _, _| panic!("must not call token_provider"))
            .with_client_factory(move |tok, _| {
                assert_eq!(tok, "supplied-valid-tok");
                Ok(Box::new(MockClient(Arc::clone(&state_ref))))
            })
            .with_sleep(|_| {});

        let res = service.run_checkin("20260000000", "", 3, 8);
        assert_eq!(res.status, "success");
        assert!(store.get("20260000000").unwrap().is_none());
    }

    // 2. Identity mismatch on supplied token fails closed even when password is provided.
    {
        let state = MockClientState::pending_for("other-student");
        let state_ref = Arc::clone(&state);
        let service = CheckinService::new()
            .with_auth_token(Some("wrong-owner-tok".into()))
            .with_token_provider(|_, _, _| panic!("must not fall back on identity mismatch"))
            .with_client_factory(move |_, _| Ok(Box::new(MockClient(Arc::clone(&state_ref)))));

        let res = service.run_checkin("20260000000", "password", 3, 8);
        assert_eq!(res.status, "data_error");
        assert_eq!(res.attempts, 1);
    }

    // 3. Expired supplied token falls back to password when password is present, fails closed without password.
    {
        let stale = MockClientState::pending_for("20260000000");
        stale.profile.lock().unwrap().clear();
        stale
            .profile
            .lock()
            .unwrap()
            .push_back(Err(ClientError::SessionExpired));
        let fresh = MockClientState::pending_for("20260000000");
        fresh
            .submit
            .lock()
            .unwrap()
            .push_back(Ok(json!({"code": 200})));
        fresh.transition.lock().unwrap().push_back(checked_in());

        let diags = Arc::new(Mutex::new(Vec::new()));
        let diags_ref = Arc::clone(&diags);
        let stale_ref = Arc::clone(&stale);
        let fresh_ref = Arc::clone(&fresh);

        let service = CheckinService::new()
            .with_auth_token(Some("expired-supplied".into()))
            .with_token_provider(|_, _, _| Ok("password-tok".into()))
            .with_client_factory(move |tok, _| {
                if tok == "expired-supplied" {
                    Ok(Box::new(MockClient(Arc::clone(&stale_ref))))
                } else {
                    Ok(Box::new(MockClient(Arc::clone(&fresh_ref))))
                }
            })
            .with_sleep(|_| {})
            .with_diagnostic(move |m| diags_ref.lock().unwrap().push(m.to_owned()));

        let res = service.run_checkin("20260000000", "password", 1, 8);
        assert_eq!(res.status, "success");
        assert!(
            diags
                .lock()
                .unwrap()
                .iter()
                .any(|m| m == "预置认证令牌已失效，回退至账号密码认证")
        );
    }

    // 4. Malformed supplied tokens fail closed BEFORE any HTTP or fallback.
    let too_long = "a".repeat(513);
    for bad in [
        "",
        "   ",
        " lead",
        "trail ",
        "bad\ntoken",
        "bad\rtoken",
        "bad\ttoken",
        "bad\0token",
        "bad\x7ftoken",
        "bad token",
        "中文token",
        too_long.as_str(),
    ] {
        let service = CheckinService::new()
            .with_auth_token(Some(bad.to_owned()))
            .with_token_provider(|_, _, _| panic!("malformed token must not call provider"))
            .with_client_factory(|_, _| panic!("malformed token must not call client_factory"));
        let res = service.run_checkin("20260000000", "password", 3, 8);
        assert_eq!(res.status, "data_error");
        assert_eq!(res.attempts, 1);
    }

    // 5. import_auth_token validates, binds to username, stores, and propagates TokenStoreError.
    {
        let store = Arc::new(MemoryTokenStore::default());
        let state = MockClientState::pending_for("20260000000");
        let state_ref = Arc::clone(&state);
        let service = CheckinService::new()
            .with_token_store(store.clone())
            .with_token_provider(|_, _, _| panic!("import must not call token_provider"))
            .with_client_factory(move |_, _| Ok(Box::new(MockClient(Arc::clone(&state_ref)))));

        let profile = service
            .import_auth_token("20260000000", "imported-tok")
            .unwrap();
        assert_eq!(profile.student_id, "20260000000");
        assert_eq!(
            store.get("20260000000").unwrap().unwrap().token,
            "imported-tok"
        );
        assert_eq!(state.submit_calls.load(Ordering::SeqCst), 0);

        let err = service
            .import_auth_token("different-user", "imported-tok")
            .err()
            .unwrap();
        assert_eq!(
            err,
            ImportTokenError::Auth(AuthError::from(AuthFailureReason::TokenExchangeFailed))
        );

        let err_bad = service
            .import_auth_token("20260000000", "bad\ntok")
            .err()
            .unwrap();
        assert_eq!(
            err_bad,
            ImportTokenError::Auth(AuthError::from(AuthFailureReason::TokenExchangeFailed))
        );
    }
    {
        let state = MockClientState::pending_for("20260000000");
        let state_ref = Arc::clone(&state);
        let service = CheckinService::new()
            .with_token_store(Arc::new(FailingSaveStore))
            .with_client_factory(move |_, _| Ok(Box::new(MockClient(Arc::clone(&state_ref)))));
        let err = service
            .import_auth_token("20260000000", "valid-tok")
            .err()
            .unwrap();
        assert_eq!(err, ImportTokenError::Store(TokenStoreError));
    }

    // 6. Supplied token expires during pre-submit business read -> falls back to password once.
    {
        let stale = MockClientState::pending_for("20260000000");
        stale.leave.lock().unwrap().clear();
        stale
            .leave
            .lock()
            .unwrap()
            .push_back(Err(ClientError::SessionExpired));
        let fresh = MockClientState::pending_for("20260000000");
        fresh
            .submit
            .lock()
            .unwrap()
            .push_back(Ok(json!({"code": 200})));
        fresh.transition.lock().unwrap().push_back(checked_in());
        let stale_ref = Arc::clone(&stale);
        let fresh_ref = Arc::clone(&fresh);
        let diags = Arc::new(Mutex::new(Vec::new()));
        let diags_ref = Arc::clone(&diags);

        let service = CheckinService::new()
            .with_auth_token(Some("mid-expired-supplied".into()))
            .with_token_provider(|_, _, _| Ok("fresh-pass-tok".into()))
            .with_client_factory(move |tok, _| {
                if tok == "mid-expired-supplied" {
                    Ok(Box::new(MockClient(Arc::clone(&stale_ref))))
                } else {
                    Ok(Box::new(MockClient(Arc::clone(&fresh_ref))))
                }
            })
            .with_sleep(|_| {})
            .with_diagnostic(move |m| diags_ref.lock().unwrap().push(m.to_owned()));

        let res = service.run_checkin("20260000000", "password", 1, 8);
        assert_eq!(res.status, "success");
        assert!(
            diags
                .lock()
                .unwrap()
                .iter()
                .any(|m| m == "预置认证令牌已失效，回退至账号密码认证")
        );
    }

    // 7. Supplied token expires on submit / confirm -> NEVER re-authenticates or re-submits!
    {
        let state = MockClientState::pending_for("20260000000");
        state
            .submit
            .lock()
            .unwrap()
            .push_back(Err(ClientError::SessionExpired));
        for _ in 0..4 {
            state
                .transition
                .lock()
                .unwrap()
                .push_back(Err(ClientError::SessionExpired));
        }
        let state_ref = Arc::clone(&state);
        let service = CheckinService::new()
            .with_auth_token(Some("submit-expired".into()))
            .with_token_provider(|_, _, _| panic!("must never re-auth after submit"))
            .with_client_factory(move |_, _| Ok(Box::new(MockClient(Arc::clone(&state_ref)))))
            .with_sleep(|_| {});

        let res = service.run_checkin("20260000000", "password", 3, 8);
        assert_eq!(res.status, "data_error");
        assert_eq!(res.attempts, 1);
        assert_eq!(state.submit_calls.load(Ordering::SeqCst), 1);
    }

    // 8. Empty password with no supplied or cached token fails closed before token_provider.
    {
        let service = CheckinService::new()
            .with_token_provider(|_, _, _| panic!("must not call token_provider without password"));
        let res = service.run_checkin("20260000000", "", 3, 8);
        assert_eq!(res.status, "data_error");
        assert_eq!(res.attempts, 1);
    }
}

#[test]
fn diagnose_and_leave_policy_behave_fail_closed() {
    // Doctor with supplied token and empty password succeeds read-only.
    {
        let state = MockClientState::pending_for("20260000000");
        state.transition.lock().unwrap().clear();
        state.transition.lock().unwrap().push_back(Ok(None));
        let state_ref = Arc::clone(&state);
        let service = CheckinService::new()
            .with_auth_token(Some("doctor-tok".into()))
            .with_token_provider(|_, _, _| panic!("doctor must use supplied token"))
            .with_client_factory(move |_, _| Ok(Box::new(MockClient(Arc::clone(&state_ref)))));

        let report = service.diagnose("20260000000", "", false, false);
        assert_eq!(
            report,
            DoctorReport {
                authentication: true,
                leave_policy: true,
                student_profile: true,
                dormitory_schema: true,
                checkin_api: true,
            }
        );
        assert_eq!(state.submit_calls.load(Ordering::SeqCst), 0);
    }

    // Active leave returns OnLeave; malformed leave returns DataError (fail-closed).
    let fixed_now = DateTime::parse_from_rfc3339("2026-12-03T21:15:00+08:00").unwrap();
    let active_records = LeaveRecords::from_items(&[json!({
        "lcztmc": "已同意",
        "kssj": "2026-12-03 08:00",
        "jssj": "2026-12-04 08:00"
    })]);
    let malformed_records = LeaveRecords::from_items(&[json!({
        "lcztmc": "已同意",
        "kssj": "not-a-date",
        "jssj": "2026-12-04 08:00"
    })]);

    for (records, expected) in [
        (active_records, CheckinStatus::OnLeave),
        (malformed_records, CheckinStatus::DataError),
    ] {
        let state = MockClientState::pending_for("20260000000");
        state.leave.lock().unwrap().clear();
        state.leave.lock().unwrap().push_back(Ok(records));
        let state_ref = Arc::clone(&state);
        let fixed: DateTime<FixedOffset> = fixed_now;
        let service = CheckinService::new()
            .with_token_provider(|_, _, _| Ok("tok".into()))
            .with_client_factory(move |_, _| Ok(Box::new(MockClient(Arc::clone(&state_ref)))))
            .with_now_shanghai(move || fixed);

        assert_eq!(service.check_in_once("20260000000", "pass"), expected);
        assert_eq!(state.submit_calls.load(Ordering::SeqCst), 0);
    }
}
