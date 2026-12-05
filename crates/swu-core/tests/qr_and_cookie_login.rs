use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use swu_core::api_models::{DormitoryInfo, JsonId, LeaveRecords, StudentProfile, Transition};
use swu_core::auth::{AuthError, AuthFailureReason};
use swu_core::client::{ClientError, SwuApiClient};
use swu_core::login::{
    AuthHttpRequest, AuthHttpResponse, AuthHttpSession, AuthSessionError, parse_office_cas_cookies,
};
use swu_core::oauth_flow::{
    CAS_SERVICE_URL, DINGTALK_CALLBACK_PATH, DINGTALK_LOGIN_URL, DingTalkQrConnectParams,
    validate_dingtalk_qrconnect_url, validate_dingtalk_redirect_hop,
    validate_dingtalk_sns_authorize_url, validate_office_cookie_redirect_hop,
};
use swu_core::qr_login::{
    MAX_QR_LIFETIME_SECS, QrLoginConfig, QrLoginError, QrLoginEvent,
    authenticate_dingtalk_qr_with_session, authenticate_with_cas_cookie_with_session,
};
use swu_core::service::{
    CachedToken, CheckinService, ImportTokenError, MemoryTokenStore, TokenStore, TokenStoreError,
};

type MockHandler =
    Box<dyn FnMut(&AuthHttpRequest) -> Result<AuthHttpResponse, AuthSessionError> + Send>;

struct ScriptedAuthSession {
    requests: Mutex<Vec<AuthHttpRequest>>,
    seeded_cookies: Mutex<Vec<Vec<(String, String)>>>,
    handler: Mutex<MockHandler>,
}

impl ScriptedAuthSession {
    fn new(
        handler: impl FnMut(&AuthHttpRequest) -> Result<AuthHttpResponse, AuthSessionError>
        + Send
        + 'static,
    ) -> Self {
        Self {
            requests: Mutex::new(Vec::new()),
            seeded_cookies: Mutex::new(Vec::new()),
            handler: Mutex::new(Box::new(handler)),
        }
    }

    fn from_queue(responses: Vec<Result<AuthHttpResponse, AuthSessionError>>) -> Self {
        let mut queue: VecDeque<_> = responses.into();
        Self::new(move |_| {
            queue
                .pop_front()
                .expect("scripted auth session response queue exhausted")
        })
    }

    fn requests(&self) -> Vec<AuthHttpRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn seeded(&self) -> Vec<Vec<(String, String)>> {
        self.seeded_cookies.lock().unwrap().clone()
    }
}

impl AuthHttpSession for ScriptedAuthSession {
    fn execute(&mut self, request: AuthHttpRequest) -> Result<AuthHttpResponse, AuthSessionError> {
        self.requests.lock().unwrap().push(request.clone());
        (self.handler.lock().unwrap())(&request)
    }

    fn seed_office_cas_cookies(&mut self, pairs: &[(String, String)]) {
        self.seeded_cookies.lock().unwrap().push(pairs.to_vec());
    }
}

fn qr_step1_response(appid: &str, state: &str, redirect_uri: &str) -> AuthHttpResponse {
    let q = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("appid", appid)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("response_type", "code")
        .append_pair("scope", "snsapi_login")
        .append_pair("state", state)
        .finish();
    AuthHttpResponse {
        url: format!("{DINGTALK_LOGIN_URL}?service=https%3A%2F%2Fof.swu.edu.cn%2F"),
        status: 302,
        location: Some(format!("https://oapi.dingtalk.com/connect/qrconnect?{q}")),
        body: Vec::new(),
    }
}

fn qr_step2_generate_ok(qr_code: &str) -> AuthHttpResponse {
    AuthHttpResponse {
        url: "https://login.dingtalk.com/user/qrcode/generate".into(),
        status: 200,
        location: None,
        body: serde_json::to_vec(&json!({
            "success": true,
            "result": qr_code,
        }))
        .unwrap(),
    }
}

fn qr_step3_poll_code(code: &str) -> AuthHttpResponse {
    AuthHttpResponse {
        url: "https://login.dingtalk.com/login/login_with_qr".into(),
        status: 200,
        location: None,
        body: serde_json::to_vec(&json!({
            "success": false,
            "code": code,
        }))
        .unwrap(),
    }
}

fn qr_step3_poll_success(appid: &str, state: &str, tmp_code: &str) -> AuthHttpResponse {
    let q = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("appid", appid)
        .append_pair("response_type", "code")
        .append_pair("scope", "snsapi_login")
        .append_pair("state", state)
        .append_pair(
            "redirect_uri",
            "https://of.swu.edu.cn:443/cas/oauth/callback/DINGTALK",
        )
        .append_pair("loginTmpCode", tmp_code)
        .finish();
    AuthHttpResponse {
        url: "https://login.dingtalk.com/login/login_with_qr".into(),
        status: 200,
        location: None,
        body: serde_json::to_vec(&json!({
            "success": true,
            "data": format!("https://oapi.dingtalk.com/connect/oauth2/sns_authorize?{q}"),
        }))
        .unwrap(),
    }
}

#[test]
fn dingtalk_url_validators_accept_live_shapes_and_reject_tampering() {
    let valid_qrconnect = "https://oapi.dingtalk.com/connect/qrconnect?appid=dingoa123&redirect_uri=https%3A%2F%2Fof.swu.edu.cn%3A443%2Fcas%2Foauth%2Fcallback%2FDINGTALK&response_type=code&scope=snsapi_login&state=st-0123456789";
    let params = validate_dingtalk_qrconnect_url(valid_qrconnect).unwrap();
    assert_eq!(
        params,
        DingTalkQrConnectParams {
            appid: "dingoa123".into(),
            redirect_uri: "https://of.swu.edu.cn:443/cas/oauth/callback/DINGTALK".into(),
            state: "st-0123456789".into(),
        }
    );
    let debug_text = format!("{params:?}");
    assert!(!debug_text.contains("st-0123456789"));
    assert!(!debug_text.contains("of.swu.edu.cn"));

    // Also allow redirect_uri without explicit :443.
    let no_port = valid_qrconnect.replace("%3A443", "");
    assert!(validate_dingtalk_qrconnect_url(&no_port).is_ok());

    for bad_qrconnect in [
        "http://oapi.dingtalk.com/connect/qrconnect?appid=a&redirect_uri=https%3A%2F%2Fof.swu.edu.cn%2Fcas%2Foauth%2Fcallback%2FDINGTALK&response_type=code&scope=snsapi_login&state=s",
        "https://user@oapi.dingtalk.com/connect/qrconnect?appid=a&redirect_uri=https%3A%2F%2Fof.swu.edu.cn%2Fcas%2Foauth%2Fcallback%2FDINGTALK&response_type=code&scope=snsapi_login&state=s",
        "https://oapi.dingtalk.com:8443/connect/qrconnect?appid=a&redirect_uri=https%3A%2F%2Fof.swu.edu.cn%2Fcas%2Foauth%2Fcallback%2FDINGTALK&response_type=code&scope=snsapi_login&state=s",
        "https://oapi.dingtalk.com.evil.com/connect/qrconnect?appid=a&redirect_uri=https%3A%2F%2Fof.swu.edu.cn%2Fcas%2Foauth%2Fcallback%2FDINGTALK&response_type=code&scope=snsapi_login&state=s",
        "https://oapi.dingtalk.com/connect/qrconnect?appid=a&redirect_uri=https%3A%2F%2Fevil.com%2Fcb&response_type=code&scope=snsapi_login&state=s",
        "https://oapi.dingtalk.com/connect/qrconnect?appid=a&redirect_uri=https%3A%2F%2Fof.swu.edu.cn%2Fcas%2Foauth%2Fcallback%2FDINGTALK%3Fx%3D1&response_type=code&scope=snsapi_login&state=s",
        "https://oapi.dingtalk.com/connect/qrconnect?appid=a&redirect_uri=https%3A%2F%2Fof.swu.edu.cn%2Fcas%2Foauth%2Fcallback%2FDINGTALK&response_type=token&scope=snsapi_login&state=s",
        "https://oapi.dingtalk.com/connect/qrconnect?appid=a&redirect_uri=https%3A%2F%2Fof.swu.edu.cn%2Fcas%2Foauth%2Fcallback%2FDINGTALK&response_type=code&scope=openid&state=s",
        "https://oapi.dingtalk.com/connect/qrconnect?appid=&redirect_uri=https%3A%2F%2Fof.swu.edu.cn%2Fcas%2Foauth%2Fcallback%2FDINGTALK&response_type=code&scope=snsapi_login&state=s",
        "https://oapi.dingtalk.com/connect/qrconnect?appid=a&redirect_uri=https%3A%2F%2Fof.swu.edu.cn%2Fcas%2Foauth%2Fcallback%2FDINGTALK&response_type=code&scope=snsapi_login&state=s#frag",
    ] {
        assert!(
            validate_dingtalk_qrconnect_url(bad_qrconnect).is_err(),
            "must reject {bad_qrconnect}"
        );
    }

    let valid_sns = "https://oapi.dingtalk.com/connect/oauth2/sns_authorize?appid=dingoa123&state=st-1&loginTmpCode=tmp-abc";
    assert_eq!(
        validate_dingtalk_sns_authorize_url(valid_sns, "dingoa123", "st-1").unwrap(),
        "tmp-abc"
    );
    assert!(validate_dingtalk_sns_authorize_url(valid_sns, "other-app", "st-1").is_err());
    assert!(validate_dingtalk_sns_authorize_url(valid_sns, "dingoa123", "other-st").is_err());
    assert!(
        validate_dingtalk_sns_authorize_url(
            "https://oapi.dingtalk.com/connect/oauth2/sns_authorize?appid=dingoa123&state=st-1&loginTmpCode=",
            "dingoa123",
            "st-1"
        )
        .is_err()
    );

    // Redirect hop allowlists.
    for ok_hop in [
        "https://oapi.dingtalk.com/connect/oauth2/sns_authorize?appid=dingoa123&state=st-1&loginTmpCode=tmp",
        &format!("https://of.swu.edu.cn{DINGTALK_CALLBACK_PATH}?code=cd1&state=st-1"),
        "https://of.swu.edu.cn/cas/login?service=https%3A%2F%2Fof.swu.edu.cn%2F",
        "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/resolve-cas-return?next=https://of.swu.edu.cn/&ticket=ST-1",
        "https://of.swu.edu.cn/&ticket=ST-1",
    ] {
        assert!(
            validate_dingtalk_redirect_hop(ok_hop, "st-1").is_ok(),
            "must accept {ok_hop}"
        );
    }
    for bad_hop in [
        "https://of.swu.edu.cn/cas/oauth/callback/DINGTALK?code=cd1&state=wrong-state",
        "https://of.swu.edu.cn/cas/oauth/callback/DINGTALK?code=&state=st-1",
        "https://uaaap.swu.edu.cn/cas/login",
        "https://idm.swu.edu.cn/am/UI/Login",
        "https://login.dingtalk.com/login/qrcode.htm",
        "https://evil.com/steal",
        "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/resolve-cas-return?next=https://evil.com/&ticket=ST-1",
        "http://of.swu.edu.cn/cas/login",
    ] {
        assert!(
            validate_dingtalk_redirect_hop(bad_hop, "st-1").is_err(),
            "must reject {bad_hop}"
        );
    }

    // Office CAS cookie redirect allowlist.
    for ok_cookie_hop in [
        "https://of.swu.edu.cn/cas/login?service=x",
        "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/resolve-cas-return?next=https://of.swu.edu.cn/&ticket=ST-2",
        "https://of.swu.edu.cn/&ticket=ST-2",
    ] {
        assert!(validate_office_cookie_redirect_hop(ok_cookie_hop).is_ok());
    }
    for bad_cookie_hop in [
        "https://of.swu.edu.cn/cas/oauth/callback/DINGTALK?code=cd1&state=st-1",
        "https://uaaap.swu.edu.cn/cas/login",
        "https://idm.swu.edu.cn/am/UI/Login",
        "https://oapi.dingtalk.com/connect/qrconnect",
        "https://evil.com/cas/login",
        "https://user@of.swu.edu.cn/cas/login",
        "https://of.swu.edu.cn:8443/cas/login",
    ] {
        assert!(
            validate_office_cookie_redirect_hop(bad_cookie_hop).is_err(),
            "cookie hop must reject {bad_cookie_hop}"
        );
    }
}

#[test]
fn parse_office_cas_cookies_enforces_strict_allowlist_and_sanitization() {
    assert_eq!(
        parse_office_cas_cookies("Cookie: _ga=123; TGC=tgt-1; theme=dark; SESSION=sess==; TGC=tgt-2; JSESSIONID=jsid-1; CASTGC=castgc-1")
            .unwrap(),
        vec![
            ("TGC".into(), "tgt-2".into()),
            ("SESSION".into(), "sess==".into()),
            ("JSESSIONID".into(), "jsid-1".into()),
            ("CASTGC".into(), "castgc-1".into()),
        ]
    );
    assert_eq!(
        parse_office_cas_cookies("cookie:TGC=abc;;").unwrap(),
        vec![("TGC".into(), "abc".into())]
    );

    let too_long = format!("TGC={}", "a".repeat(4097));
    for bad in [
        "",
        "   ",
        "Cookie:   ",
        "_ga=123; theme=dark",
        "TGC=abc; broken_segment",
        "TGC=",
        "TGC=a b",
        "TGC=abc\r\nX-Evil: 1",
        "TGC=abc\n",
        "TGC=abc\0",
        "TGC=abc\tdef",
        "TGC=中文",
        "TGC(=abc",
        too_long.as_str(),
    ] {
        assert_eq!(
            parse_office_cas_cookies(bad),
            Err(AuthError::from(AuthFailureReason::TokenExchangeFailed)),
            "must reject {bad:?}"
        );
    }
}

#[test]
fn dingtalk_qr_login_completes_live_five_hop_flow_and_emits_ordered_events() {
    let appid = "dingoa_live_app";
    let state = "state-secret-123";
    let redirect_uri = "https://of.swu.edu.cn:443/cas/oauth/callback/DINGTALK";
    let qr_code = "QR_CODE_999";
    let tmp_code = "LOGIN_TMP_777";

    let mut session = ScriptedAuthSession::from_queue(vec![
        Ok(qr_step1_response(appid, state, redirect_uri)),
        Ok(qr_step2_generate_ok(qr_code)),
        Ok(qr_step3_poll_code("11021")),
        Ok(qr_step3_poll_code("11041")),
        Ok(qr_step3_poll_code("11041")),
        Ok(qr_step3_poll_success(appid, state, tmp_code)),
        // Hop 1: sns_authorize -> 302 callback/DINGTALK
        Ok(AuthHttpResponse {
            url: "https://oapi.dingtalk.com/connect/oauth2/sns_authorize".into(),
            status: 302,
            location: Some(format!(
                "https://of.swu.edu.cn/cas/oauth/callback/DINGTALK?code=DT-CODE-1&state={state}"
            )),
            body: Vec::new(),
        }),
        // Hop 2: callback/DINGTALK -> 302 /cas/login
        Ok(AuthHttpResponse {
            url: format!("https://of.swu.edu.cn/cas/oauth/callback/DINGTALK?code=DT-CODE-1&state={state}"),
            status: 302,
            location: Some("https://of.swu.edu.cn/cas/login?service=https%3A%2F%2Fof.swu.edu.cn%2F".into()),
            body: Vec::new(),
        }),
        // Hop 3: /cas/login -> 302 resolve-cas-return (must NOT stop here!)
        Ok(AuthHttpResponse {
            url: "https://of.swu.edu.cn/cas/login".into(),
            status: 302,
            location: Some(
                "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/resolve-cas-return?next=https://of.swu.edu.cn/&ticket=ST-QR-FINAL"
                    .into(),
            ),
            body: Vec::new(),
        }),
        // Hop 4: resolve-cas-return -> 302 /&ticket=...
        Ok(AuthHttpResponse {
            url: "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/resolve-cas-return?next=https://of.swu.edu.cn/&ticket=ST-QR-FINAL".into(),
            status: 302,
            location: Some("https://of.swu.edu.cn/&ticket=ST-QR-FINAL".into()),
            body: Vec::new(),
        }),
        // Hop 5: /&ticket=... -> 404
        Ok(AuthHttpResponse {
            url: "https://of.swu.edu.cn/&ticket=ST-QR-FINAL".into(),
            status: 404,
            location: None,
            body: Vec::new(),
        }),
        // Step 5: exchange-token
        Ok(AuthHttpResponse {
            url: "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/exchange-token".into(),
            status: 200,
            location: None,
            body: br#"{"data":"qr-final-token"}"#.to_vec(),
        }),
    ]);

    let cancel = AtomicBool::new(false);
    let mut events = Vec::new();
    let config = QrLoginConfig {
        timeout: Duration::from_secs(600), // clamped to MAX_QR_LIFETIME_SECS
        poll_timeout: Duration::from_secs(20),
        max_redirects: 10,
    };

    let token =
        authenticate_dingtalk_qr_with_session(&mut session, config, &cancel, |ev| events.push(ev))
            .unwrap();
    assert_eq!(token, "qr-final-token");

    assert_eq!(events.len(), 3);
    match &events[0] {
        QrLoginEvent::QrReady {
            qr_url,
            expires_in_secs,
        } => {
            assert_eq!(*expires_in_secs, MAX_QR_LIFETIME_SECS);
            assert!(qr_url.starts_with("https://oapi.dingtalk.com/connect/qrcommit?"));
            assert!(qr_url.contains("showmenu=false"));
            assert!(qr_url.contains("code=QR_CODE_999"));
            assert!(qr_url.contains("appid=dingoa_live_app"));
        }
        other => panic!("unexpected first event: {other:?}"),
    }
    assert_eq!(events[1], QrLoginEvent::ScannedAwaitingConfirm);
    assert_eq!(events[2], QrLoginEvent::ExchangingToken);

    let reqs = session.requests();
    assert_eq!(reqs.len(), 12);
    assert!(reqs[0].url.starts_with(DINGTALK_LOGIN_URL));
    assert!(reqs[0].url.contains("service="));
    assert_eq!(
        reqs[1].headers.get("Referer").map(String::as_str),
        Some("https://login.dingtalk.com/login/qrcode.htm")
    );
    assert_eq!(reqs[2].method, "POST");
    assert_eq!(
        reqs[2].url,
        "https://login.dingtalk.com/login/login_with_qr"
    );
    assert_eq!(
        reqs[2].headers.get("Origin").map(String::as_str),
        Some("https://login.dingtalk.com")
    );
    assert_eq!(
        reqs[2].headers.get("X-Requested-With").map(String::as_str),
        Some("XMLHttpRequest")
    );
    let poll_form = reqs[2].form.as_ref().unwrap();
    assert_eq!(poll_form["qrCode"], qr_code);
    assert_eq!(poll_form["pdmToken"], "");
    assert_eq!(poll_form["bizScene"], "http_third_party");
    assert_eq!(poll_form["sceneId"], appid);
    assert!(reqs[6].url.contains("loginTmpCode=LOGIN_TMP_777"));
    assert_eq!(
        reqs[11].url,
        "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/exchange-token?token=ST-QR-FINAL&remember=true"
    );
    assert!(!CAS_SERVICE_URL.is_empty());
}

#[test]
fn dingtalk_qr_login_rejects_expired_cancelled_untrusted_and_failure_states_without_leaks() {
    let appid = "dingoa_app";
    let state = "state-secret-token";
    let redirect_uri = "https://of.swu.edu.cn:443/cas/oauth/callback/DINGTALK";

    // 1. Pre-cancelled stops immediately with zero HTTP requests.
    {
        let mut session = ScriptedAuthSession::from_queue(vec![]);
        let cancel = AtomicBool::new(true);
        let err = authenticate_dingtalk_qr_with_session(
            &mut session,
            QrLoginConfig::default(),
            &cancel,
            |_| {},
        )
        .unwrap_err();
        assert_eq!(err, QrLoginError::Cancelled);
        assert!(session.requests().is_empty());
    }

    // 2. Cancelled from QrReady event stops before first poll.
    {
        let mut session = ScriptedAuthSession::from_queue(vec![
            Ok(qr_step1_response(appid, state, redirect_uri)),
            Ok(qr_step2_generate_ok("QR-1")),
        ]);
        let cancel = AtomicBool::new(false);
        let err = authenticate_dingtalk_qr_with_session(
            &mut session,
            QrLoginConfig::default(),
            &cancel,
            |ev| {
                if matches!(ev, QrLoginEvent::QrReady { .. }) {
                    cancel.store(true, Ordering::Release);
                }
            },
        )
        .unwrap_err();
        assert_eq!(err, QrLoginError::Cancelled);
        assert_eq!(session.requests().len(), 2);
    }

    // 3. DingTalk 11019 -> Expired.
    {
        let mut session = ScriptedAuthSession::from_queue(vec![
            Ok(qr_step1_response(appid, state, redirect_uri)),
            Ok(qr_step2_generate_ok("QR-1")),
            Ok(qr_step3_poll_code("11019")),
        ]);
        let cancel = AtomicBool::new(false);
        let err = authenticate_dingtalk_qr_with_session(
            &mut session,
            QrLoginConfig::default(),
            &cancel,
            |_| {},
        )
        .unwrap_err();
        assert_eq!(err, QrLoginError::Expired);
    }

    // 4. Untrusted redirect in Step 4 fails closed with UntrustedRedirect before requesting target.
    {
        let mut session = ScriptedAuthSession::from_queue(vec![
            Ok(qr_step1_response(appid, state, redirect_uri)),
            Ok(qr_step2_generate_ok("QR-1")),
            Ok(qr_step3_poll_success(appid, state, "TMP-1")),
            Ok(AuthHttpResponse {
                url: "https://oapi.dingtalk.com/connect/oauth2/sns_authorize".into(),
                status: 302,
                location: Some("https://evil.invalid/steal?code=1&state=state-secret-token".into()),
                body: Vec::new(),
            }),
        ]);
        let cancel = AtomicBool::new(false);
        let err = authenticate_dingtalk_qr_with_session(
            &mut session,
            QrLoginConfig::default(),
            &cancel,
            |_| {},
        )
        .unwrap_err();
        assert_eq!(err, QrLoginError::UntrustedRedirect);
        assert_eq!(session.requests().len(), 4);
    }

    // 5. State mismatch in Step 4 callback redirect fails closed with UntrustedRedirect.
    {
        let mut session = ScriptedAuthSession::from_queue(vec![
            Ok(qr_step1_response(appid, state, redirect_uri)),
            Ok(qr_step2_generate_ok("QR-1")),
            Ok(qr_step3_poll_success(appid, state, "TMP-1")),
            Ok(AuthHttpResponse {
                url: "https://oapi.dingtalk.com/connect/oauth2/sns_authorize".into(),
                status: 302,
                location: Some(
                    "https://of.swu.edu.cn/cas/oauth/callback/DINGTALK?code=c&state=TAMPERED"
                        .into(),
                ),
                body: Vec::new(),
            }),
        ]);
        let cancel = AtomicBool::new(false);
        let err = authenticate_dingtalk_qr_with_session(
            &mut session,
            QrLoginConfig::default(),
            &cancel,
            |_| {},
        )
        .unwrap_err();
        assert_eq!(err, QrLoginError::UntrustedRedirect);
        assert_eq!(session.requests().len(), 4);
    }

    // 6. Step 1 discovery failure, Step 2 generate failure, Step 5 token exchange failure.
    {
        let mut s1 = ScriptedAuthSession::from_queue(vec![Ok(AuthHttpResponse {
            url: DINGTALK_LOGIN_URL.into(),
            status: 200,
            location: None,
            body: b"SECRET_HTML".to_vec(),
        })]);
        let err = authenticate_dingtalk_qr_with_session(
            &mut s1,
            QrLoginConfig::default(),
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap_err();
        assert_eq!(err, QrLoginError::DiscoveryFailed);
        assert!(!format!("{err} {err:?}").contains("SECRET_HTML"));

        let mut s2 = ScriptedAuthSession::from_queue(vec![
            Ok(qr_step1_response(appid, state, redirect_uri)),
            Ok(AuthHttpResponse {
                url: "https://login.dingtalk.com/user/qrcode/generate".into(),
                status: 200,
                location: None,
                body: br#"{"success":false,"result":""}"#.to_vec(),
            }),
        ]);
        assert_eq!(
            authenticate_dingtalk_qr_with_session(
                &mut s2,
                QrLoginConfig::default(),
                &AtomicBool::new(false),
                |_| {},
            )
            .unwrap_err(),
            QrLoginError::GenerateFailed
        );

        let mut s5 = ScriptedAuthSession::from_queue(vec![
            Ok(qr_step1_response(appid, state, redirect_uri)),
            Ok(qr_step2_generate_ok("QR-1")),
            Ok(qr_step3_poll_success(appid, state, "TMP-1")),
            Ok(AuthHttpResponse {
                url: "https://of.swu.edu.cn/&ticket=ST-BAD".into(),
                status: 404,
                location: None,
                body: Vec::new(),
            }),
            Ok(AuthHttpResponse {
                url: "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/exchange-token".into(),
                status: 200,
                location: None,
                body: br#"{"data":""}"#.to_vec(),
            }),
        ]);
        assert_eq!(
            authenticate_dingtalk_qr_with_session(
                &mut s5,
                QrLoginConfig::default(),
                &AtomicBool::new(false),
                |_| {},
            )
            .unwrap_err(),
            QrLoginError::TokenExchangeFailed
        );
    }

    // 7. Deadline expiration on repeated 11021 -> Expired.
    {
        let mut session = ScriptedAuthSession::new({
            let mut step = 0usize;
            move |_| {
                step += 1;
                match step {
                    1 => Ok(qr_step1_response(appid, state, redirect_uri)),
                    2 => Ok(qr_step2_generate_ok("QR-1")),
                    _ => Ok(qr_step3_poll_code("11021")),
                }
            }
        });
        let config = QrLoginConfig {
            timeout: Duration::from_secs(1),
            poll_timeout: Duration::from_secs(5),
            max_redirects: 10,
        };
        let err = authenticate_dingtalk_qr_with_session(
            &mut session,
            config,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap_err();
        assert_eq!(err, QrLoginError::Expired);
    }

    // 8. Transient HTTP 503 on Step 3 poll -> NetworkError; max_redirects exceeded -> CallbackRejected.
    {
        let mut s_net = ScriptedAuthSession::from_queue(vec![
            Ok(qr_step1_response(appid, state, redirect_uri)),
            Ok(qr_step2_generate_ok("QR-1")),
            Ok(AuthHttpResponse {
                url: "https://login.dingtalk.com/login/login_with_qr".into(),
                status: 503,
                location: None,
                body: Vec::new(),
            }),
        ]);
        assert_eq!(
            authenticate_dingtalk_qr_with_session(
                &mut s_net,
                QrLoginConfig::default(),
                &AtomicBool::new(false),
                |_| {},
            )
            .unwrap_err(),
            QrLoginError::NetworkError
        );

        let mut s_redir = ScriptedAuthSession::from_queue(vec![
            Ok(qr_step1_response(appid, state, redirect_uri)),
            Ok(qr_step2_generate_ok("QR-1")),
            Ok(qr_step3_poll_success(appid, state, "TMP-1")),
            Ok(AuthHttpResponse {
                url: "https://oapi.dingtalk.com/connect/oauth2/sns_authorize".into(),
                status: 302,
                location: Some(format!(
                    "https://of.swu.edu.cn/cas/oauth/callback/DINGTALK?code=DT-CODE&state={state}"
                )),
                body: Vec::new(),
            }),
            Ok(AuthHttpResponse {
                url: format!(
                    "https://of.swu.edu.cn/cas/oauth/callback/DINGTALK?code=DT-CODE&state={state}"
                ),
                status: 302,
                location: Some("https://of.swu.edu.cn/cas/login".into()),
                body: Vec::new(),
            }),
        ]);
        let config = QrLoginConfig {
            timeout: Duration::from_secs(10),
            poll_timeout: Duration::from_secs(10),
            max_redirects: 1,
        };
        assert_eq!(
            authenticate_dingtalk_qr_with_session(
                &mut s_redir,
                config,
                &AtomicBool::new(false),
                |_| {},
            )
            .unwrap_err(),
            QrLoginError::CallbackRejected
        );
    }

    for err in [
        QrLoginError::DiscoveryFailed,
        QrLoginError::GenerateFailed,
        QrLoginError::Expired,
        QrLoginError::Cancelled,
        QrLoginError::CallbackRejected,
        QrLoginError::UntrustedRedirect,
        QrLoginError::TokenExchangeFailed,
        QrLoginError::NetworkError,
    ] {
        let msg = format!("{err}");
        assert!(!msg.is_empty());
        assert!(!msg.contains("http"));
        assert!(!msg.contains("TGC"));
    }
}

#[test]
fn cas_cookie_auth_seeds_only_allowlisted_cookies_and_blocks_external_redirects() {
    // 1. Happy path through /cas/login -> resolve-cas-return -> 404 landing -> exchange-token.
    {
        let mut session = ScriptedAuthSession::from_queue(vec![
            Ok(AuthHttpResponse {
                url: "https://of.swu.edu.cn/cas/login".into(),
                status: 302,
                location: Some(
                    "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/resolve-cas-return?next=https://of.swu.edu.cn/&ticket=ST-CK-1"
                        .into(),
                ),
                body: Vec::new(),
            }),
            Ok(AuthHttpResponse {
                url: "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/resolve-cas-return?next=https://of.swu.edu.cn/&ticket=ST-CK-1".into(),
                status: 302,
                location: Some("https://of.swu.edu.cn/&ticket=ST-CK-1".into()),
                body: Vec::new(),
            }),
            Ok(AuthHttpResponse {
                url: "https://of.swu.edu.cn/&ticket=ST-CK-1".into(),
                status: 404,
                location: None,
                body: Vec::new(),
            }),
            Ok(AuthHttpResponse {
                url: "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/exchange-token".into(),
                status: 200,
                location: None,
                body: br#"{"data":"cookie-bearer-ok"}"#.to_vec(),
            }),
        ]);

        let tok = authenticate_with_cas_cookie_with_session(
            &mut session,
            "Cookie: _ga=123; TGC=tgt-1; SESSION=sess-1",
        )
        .unwrap();
        assert_eq!(tok, "cookie-bearer-ok");
        assert_eq!(
            session.seeded(),
            vec![vec![
                ("TGC".into(), "tgt-1".into()),
                ("SESSION".into(), "sess-1".into()),
            ]]
        );
        let reqs = session.requests();
        assert_eq!(reqs.len(), 4);
        assert!(
            reqs[0]
                .url
                .starts_with("https://of.swu.edu.cn/cas/login?service=")
        );
        assert_eq!(
            reqs[3].url,
            "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/exchange-token?token=ST-CK-1&remember=true"
        );
    }

    // 2. Redirect outside of.swu.edu.cn (e.g. uaaap or evil.com) fails closed immediately.
    for ext in [
        "https://uaaap.swu.edu.cn/cas/login",
        "https://evil.com/steal-cookies",
    ] {
        let mut session = ScriptedAuthSession::from_queue(vec![Ok(AuthHttpResponse {
            url: "https://of.swu.edu.cn/cas/login".into(),
            status: 302,
            location: Some(ext.into()),
            body: Vec::new(),
        })]);
        let err = authenticate_with_cas_cookie_with_session(&mut session, "TGC=tgt-1").unwrap_err();
        assert_eq!(err.reason, AuthFailureReason::OAuthFlowChanged);
        assert_eq!(session.requests().len(), 1);
    }

    // 3. HTTP 200 login form (expired cookie) fails closed cleanly as CredentialRejected.
    {
        let mut session = ScriptedAuthSession::from_queue(vec![Ok(AuthHttpResponse {
            url: "https://of.swu.edu.cn/cas/login".into(),
            status: 200,
            location: None,
            body: b"<html>login</html>".to_vec(),
        })]);
        let err =
            authenticate_with_cas_cookie_with_session(&mut session, "TGC=expired").unwrap_err();
        assert_eq!(err.reason, AuthFailureReason::CredentialRejected);
    }
}

struct StubClient(String);

impl SwuApiClient for StubClient {
    fn get_student_profile(&self) -> Result<StudentProfile, ClientError> {
        Ok(StudentProfile {
            student_id: self.0.clone(),
        })
    }
    fn get_dormitory_info(&self) -> Result<DormitoryInfo, ClientError> {
        unreachable!()
    }
    fn get_transition(&self) -> Result<Option<Transition>, ClientError> {
        unreachable!()
    }
    fn get_leave_record_set(&self) -> Result<LeaveRecords, ClientError> {
        unreachable!()
    }
    fn submit_checkin_form(
        &self,
        _form_id: &JsonId,
        _payload: &Value,
    ) -> Result<Value, ClientError> {
        unreachable!()
    }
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
fn service_import_from_cas_cookie_binds_student_id_and_never_stores_cookie() {
    let store = Arc::new(MemoryTokenStore::default());
    let seen_cookie = Arc::new(Mutex::new(None::<String>));
    let seen_cookie_ref = Arc::clone(&seen_cookie);

    let service = CheckinService::new()
        .with_token_store(store.clone())
        .with_cookie_authenticator(move |raw_cookie, _timeout| {
            *seen_cookie_ref.lock().unwrap() = Some(raw_cookie.to_owned());
            Ok("exchanged-bearer-tok".to_owned())
        })
        .with_client_factory(|tok, _| {
            assert_eq!(tok, "exchanged-bearer-tok");
            Ok(Box::new(StubClient("20260000001".to_owned())))
        });

    let profile = service
        .import_from_cas_cookie("20260000001", "TGC=raw-cookie-secret")
        .unwrap();
    assert_eq!(profile.student_id, "20260000001");
    assert_eq!(
        seen_cookie.lock().unwrap().as_deref(),
        Some("TGC=raw-cookie-secret")
    );
    let saved = store.get("20260000001").unwrap().unwrap();
    assert_eq!(saved.token, "exchanged-bearer-tok");
    assert_eq!(saved.student_id, "20260000001");
    assert!(!saved.token.contains("raw-cookie-secret"));

    // Student ID mismatch fails closed and stores nothing for the mismatched user.
    let mismatch = service
        .import_from_cas_cookie("20269999999", "TGC=raw-cookie-secret")
        .err()
        .unwrap();
    assert_eq!(
        mismatch,
        ImportTokenError::Auth(AuthError::from(AuthFailureReason::TokenExchangeFailed))
    );
    assert_eq!(store.get("20269999999").unwrap(), None);

    // Empty/whitespace username fails before invoking cookie_authenticator.
    let guard_service = CheckinService::new()
        .with_cookie_authenticator(|_, _| panic!("must not call cookie_authenticator"));
    assert_eq!(
        guard_service
            .import_from_cas_cookie("   ", "TGC=tgt")
            .err()
            .unwrap(),
        ImportTokenError::Auth(AuthError::from(AuthFailureReason::TokenExchangeFailed))
    );

    // TokenStore save failure propagates ImportTokenError::Store.
    let failing_store_service = CheckinService::new()
        .with_token_store(Arc::new(FailingSaveStore))
        .with_cookie_authenticator(|_, _| Ok("exchanged-bearer-tok".to_owned()))
        .with_client_factory(|_, _| Ok(Box::new(StubClient("20260000001".to_owned()))));
    assert_eq!(
        failing_store_service
            .import_from_cas_cookie("20260000001", "TGC=tgt")
            .err()
            .unwrap(),
        ImportTokenError::Store(TokenStoreError)
    );
}

#[cfg(feature = "qr-render")]
#[test]
fn qr_render_encodes_and_renders_utf8_and_rgb8_with_correct_polarity() {
    use swu_core::qr_render::{QrRenderError, encode_qr_matrix};

    let matrix =
        encode_qr_matrix("https://oapi.dingtalk.com/connect/qrcommit?showmenu=false&code=test")
            .unwrap();
    let size = matrix.size();
    assert!(size >= 21);
    assert_eq!(size % 4, 1);
    // Standard QR top-left 7x7 finder corners and inner ring.
    assert!(matrix.is_dark(0, 0));
    assert!(matrix.is_dark(0, 6));
    assert!(matrix.is_dark(6, 0));
    assert!(!matrix.is_dark(1, 1));
    assert!(matrix.is_dark(2, 2));
    assert!(!matrix.is_dark(size, size));

    // Oversized payload fails cleanly.
    let huge = "A".repeat(5000);
    assert_eq!(encode_qr_matrix(&huge), Err(QrRenderError));

    // Dark terminal (`invert = false`): white quiet zone uses lit blocks, dark modules use ' '.
    let dark_term = matrix.render_terminal_utf8(false);
    let dark_lines: Vec<&str> = dark_term.lines().collect();
    let total = size + 4;
    assert_eq!(dark_lines.len(), total.div_ceil(2));
    assert!(dark_lines.iter().all(|line| line.chars().count() == total));
    assert!(dark_lines[0].chars().all(|c| c == '█'));
    // `total` is odd so bottom quiet zone row 1 pairs with out-of-bounds background -> '▀'.
    assert!(dark_lines.last().unwrap().chars().all(|c| c == '▀'));
    // Row 2 pairs QR row 0 (finder dark corners at c=2..9) and QR row 1: c=0..2 are quiet zone -> '█'.
    let row2_chars: Vec<char> = dark_lines[1].chars().collect();
    assert_eq!(row2_chars[0], '█');
    assert_eq!(row2_chars[1], '█');
    assert_eq!(row2_chars[2], ' '); // (0,0) dark + (1,0) dark -> both spaces!
    assert_eq!(row2_chars[3], '▄'); // (0,1) dark + (1,1) light -> bottom lit!

    // Light terminal (`invert = true`): quiet zone uses ' ', dark modules emit lit blocks.
    let light_term = matrix.render_terminal_utf8(true);
    let light_lines: Vec<&str> = light_term.lines().collect();
    assert_eq!(light_lines.len(), total.div_ceil(2));
    assert!(light_lines[0].chars().all(|c| c == ' '));
    assert!(light_lines.last().unwrap().chars().all(|c| c == ' '));
    let light_row2: Vec<char> = light_lines[1].chars().collect();
    assert_eq!(light_row2[0], ' ');
    assert_eq!(light_row2[1], ' ');
    assert_eq!(light_row2[2], '█'); // (0,0) dark + (1,0) dark -> both lit!
    assert_eq!(light_row2[3], '▀'); // (0,1) dark + (1,1) light -> top lit!

    // RGB8 rasterization: scale=0 clamps to 1; scale=2 doubles dimensions.
    let (w1, h1, buf1) = matrix.render_rgb8_image(0, 2);
    assert_eq!(w1 as usize, size + 4);
    assert_eq!(h1, w1);
    assert_eq!(buf1.len(), (w1 as usize) * (h1 as usize) * 3);

    let (w2, h2, buf2) = matrix.render_rgb8_image(2, 2);
    assert_eq!(w2 as usize, (size + 4) * 2);
    assert_eq!(h2, w2);
    assert_eq!(buf2.len(), (w2 as usize) * (h2 as usize) * 3);
    // Top-left quiet-zone pixel is white [255, 255, 255].
    assert_eq!(&buf2[0..3], &[255, 255, 255]);
    // Finder module (0, 0) at pixel (y = 2*2 = 4, x = 2*2 = 4) is black [0, 0, 0].
    let finder_offset = (4 * (w2 as usize) + 4) * 3;
    assert_eq!(&buf2[finder_offset..finder_offset + 3], &[0, 0, 0]);
    // Finder inner light module (1, 1) at pixel (y = 3*2 = 6, x = 3*2 = 6) is white [255, 255, 255].
    let ring_offset = (6 * (w2 as usize) + 6) * 3;
    assert_eq!(&buf2[ring_offset..ring_offset + 3], &[255, 255, 255]);
}
