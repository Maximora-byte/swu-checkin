use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::Value;
use swu_core::auth::{AuthError, AuthFailureReason};
use swu_core::des::des_encrypt_pair;
use swu_core::identity::{choose_identity_code, identity_selection_data};
use swu_core::login::{
    AuthHttpRequest, AuthHttpResponse, AuthHttpSession, AuthSessionError, CaptchaProvider,
    CaptchaProviderError, MAX_CAPTCHA_BYTES, SessionCookieJar, authenticate_token_with_session,
    transform_ticket, validate_login_result_text,
};
use swu_core::oauth_flow::{
    build_cas_callback_url, build_login_form_data, describe_auth_response, extract_ticket_from_url,
    parse_login_form, validate_cas_callback_response, validate_idm_login_response,
};

fn fixtures() -> Value {
    serde_json::from_str(include_str!(
        "../../../tests/contract/golden/oauth_fixtures.json"
    ))
    .unwrap()
}

struct MockCaptcha {
    answers: Mutex<VecDeque<Result<Option<String>, CaptchaProviderError>>>,
    received_images: Mutex<Vec<Vec<u8>>>,
}

impl MockCaptcha {
    fn new(items: Vec<Result<Option<String>, CaptchaProviderError>>) -> Self {
        Self {
            answers: Mutex::new(items.into()),
            received_images: Mutex::new(Vec::new()),
        }
    }

    fn call_count(&self) -> usize {
        self.received_images.lock().unwrap().len()
    }
}

impl CaptchaProvider for MockCaptcha {
    fn solve(&self, image_bytes: &[u8]) -> Result<Option<String>, CaptchaProviderError> {
        self.received_images
            .lock()
            .unwrap()
            .push(image_bytes.to_vec());
        self.answers
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected captcha solve call")
    }
}

type MockHandler =
    Box<dyn FnMut(&AuthHttpRequest) -> Result<AuthHttpResponse, AuthSessionError> + Send>;

struct ScriptedAuthSession {
    requests: Mutex<Vec<AuthHttpRequest>>,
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
            handler: Mutex::new(Box::new(handler)),
        }
    }

    fn requests(&self) -> Vec<AuthHttpRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl AuthHttpSession for ScriptedAuthSession {
    fn execute(&mut self, request: AuthHttpRequest) -> Result<AuthHttpResponse, AuthSessionError> {
        self.requests.lock().unwrap().push(request.clone());
        (self.handler.lock().unwrap())(&request)
    }
}

fn discovery_responses(cases: &Value) -> Vec<AuthHttpResponse> {
    cases["discovery"]["responses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| AuthHttpResponse {
            url: row["response_url"].as_str().unwrap().to_owned(),
            status: row["status"].as_u64().unwrap() as u16,
            location: row["location"].as_str().map(str::to_owned),
            body: row["html"].as_str().unwrap().as_bytes().to_vec(),
        })
        .collect()
}

#[test]
fn parse_login_form_and_build_login_data_match_python_contract() {
    let cases = fixtures();
    let responses = cases["discovery"]["responses"].as_array().unwrap();
    let idm_authorize_url = responses[3]["request"].as_str().unwrap();
    let login_page = responses[4]["response_url"].as_str().unwrap();
    let login_html = responses[4]["html"].as_str().unwrap();

    let flow = parse_login_form(
        login_html,
        login_page,
        "0123456789abcdef0123456789abcdef",
        "https://of.swu.edu.cn/cas/oauth/callback/SWU_CAS2_FEDERAL",
        idm_authorize_url,
    )
    .unwrap();

    assert_eq!(flow.form_action, "https://idm.swu.edu.cn/am/UI/Login");
    assert_eq!(flow.code_random, "random-value");
    assert_eq!(flow.captcha_url, "https://idm.swu.edu.cn/am/validate.code");
    assert_eq!(
        flow.hidden_fields.get("serverNonce").map(String::as_str),
        Some("nonce-value")
    );
    assert!(!format!("{flow:?}").contains("random-value"));
    assert!(!format!("{flow:?}").contains("0123456789abcdef0123456789abcdef"));

    let form_data = build_login_form_data(&flow, "ENC_USER", "ENC_PASS", "Ab12");
    assert_eq!(form_data["IDToken1"], "ENC_USER");
    assert_eq!(form_data["IDToken2"], "ENC_PASS");
    assert_eq!(form_data["IDToken3"], "");
    assert_eq!(form_data["validateCode"], "Ab12");
    assert_eq!(form_data["serverNonce"], "nonce-value");
    assert_eq!(form_data["encoded"], "true");
    assert_eq!(form_data["goto"], flow.goto_value());
}

#[test]
fn identity_selection_data_forces_program_owned_fields_and_rejects_tampering() {
    let html = r#"
        <input name="identityDefault">
        <script>var defaultCodes = "u:本科生;p:研究生";</script>
        <form name="Login" method="post" action="/am/UI/Login">
            <input type="hidden" name="IDToken1" value="attacker">
            <input type="hidden" name="goto" value="attacker-goto">
            <input type="hidden" name="SunQueryParamsString" value="abc=">
            <input type="hidden" name="extraToken" value="keep-me">
            <input type="text" name="visibleField" value="ignored">
        </form>
    "#;
    assert_eq!(choose_identity_code(html).as_deref(), Some("p"));
    let data = identity_selection_data(html, "p", "trusted-goto").unwrap();
    assert_eq!(data["IDToken1"], "p");
    assert_eq!(data["IDToken2"], "");
    assert_eq!(data["IDToken3"], "");
    assert_eq!(data["goto"], "trusted-goto");
    assert_eq!(data["SunQueryParamsString"], "abc=");
    assert_eq!(data["extraToken"], "keep-me");
    assert_eq!(data["encoded"], "true");
    assert_eq!(data["gx_charset"], "UTF-8");
    assert!(!data.contains_key("visibleField"));

    // Duplicate field names must fail closed.
    let dup = r#"<form name="Login"><input type="hidden" name="dup" value="1"><input type="hidden" name="dup" value="2"></form>"#;
    assert!(identity_selection_data(dup, "p", "trusted-goto").is_err());

    // Missing or duplicate Login form must fail closed.
    assert!(identity_selection_data("<div>no form</div>", "p", "trusted-goto").is_err());
}

#[test]
fn transform_ticket_extract_ticket_and_callback_validation_match_golden() {
    assert_eq!(transform_ticket("ST-09AZaz:/!"), "CD-54KJpo:/!");
    assert_eq!(transform_ticket("0123456789"), "5678901234");
    assert_eq!(transform_ticket("AZaz"), "KJpo");

    let cases = fixtures();
    for row in cases["tickets"].as_array().unwrap() {
        let url = row["url"].as_str().unwrap();
        assert_eq!(
            extract_ticket_from_url(url).as_deref(),
            row["expected"].as_str()
        );
    }
    assert_eq!(
        extract_ticket_from_url("https://of.swu.edu.cn/&ticket=ST-abc%2D123").as_deref(),
        Some("ST-abc-123")
    );
    assert_eq!(
        extract_ticket_from_url(
            "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/resolve-cas-return?next=https://of.swu.edu.cn/&ticket=ST-qs"
        )
        .as_deref(),
        Some("ST-qs")
    );
    assert!(
        validate_idm_login_response(
            412,
            "https://uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize?ticket=ST-1"
        )
        .is_ok()
    );
    assert!(validate_idm_login_response(412, "https://uaaap.swu.edu.cn/cas/login").is_err());
    assert!(validate_cas_callback_response(404, "https://of.swu.edu.cn/&ticket=ST-2").is_ok());
    assert!(validate_cas_callback_response(404, "https://of.swu.edu.cn/missing").is_err());

    assert_eq!(
        describe_auth_response(404, "https://of.swu.edu.cn/&ticket=TOPSECRET"),
        "status=404 host=of.swu.edu.cn path=/<ticket-landing>"
    );

    let responses = cases["discovery"]["responses"].as_array().unwrap();
    let flow = parse_login_form(
        responses[4]["html"].as_str().unwrap(),
        responses[4]["response_url"].as_str().unwrap(),
        "0123456789abcdef0123456789abcdef",
        "https://of.swu.edu.cn/cas/oauth/callback/SWU_CAS2_FEDERAL",
        responses[3]["request"].as_str().unwrap(),
    )
    .unwrap();
    let cb = build_cas_callback_url(&flow, "TRANSFORMED").unwrap();
    assert_eq!(
        cb,
        "https://of.swu.edu.cn/cas/oauth/callback/SWU_CAS2_FEDERAL?code=TRANSFORMED%40%40hxbeat&state=0123456789abcdef0123456789abcdef"
    );
}

#[test]
fn authenticate_token_completes_full_flow_with_identity_selection_and_412_404() {
    let cases = fixtures();
    let mut queue: VecDeque<AuthHttpResponse> = discovery_responses(&cases).into();
    // Captcha download
    queue.push_back(AuthHttpResponse {
        url: "https://idm.swu.edu.cn/am/validate.code".into(),
        status: 200,
        location: None,
        body: b"PNG-BYTES".to_vec(),
    });
    // Login submit -> identity selection page
    let identity_html = r#"
        <input name="identityDefault">
        <script>var defaultCodes = "u:本科生;p:研究生";</script>
        <form name="Login" method="post" action="/am/UI/Login">
            <input type="hidden" name="SunQueryParamsString" value="id-sun">
        </form>
    "#;
    queue.push_back(AuthHttpResponse {
        url: "https://idm.swu.edu.cn/am/UI/Login".into(),
        status: 200,
        location: None,
        body: identity_html.as_bytes().to_vec(),
    });
    // Identity submit -> 302 to callbackAuthorize -> 412 with ticket
    queue.push_back(AuthHttpResponse {
        url: "https://idm.swu.edu.cn/am/UI/Login".into(),
        status: 302,
        location: Some(
            "https://uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize?ticket=ST-09Az".into(),
        ),
        body: Vec::new(),
    });
    queue.push_back(AuthHttpResponse {
        url: "https://uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize?ticket=ST-09Az".into(),
        status: 412,
        location: None,
        body: Vec::new(),
    });
    // CAS callback -> 302 to 404 ticket landing
    queue.push_back(AuthHttpResponse {
        url: "https://of.swu.edu.cn/cas/oauth/callback/SWU_CAS2_FEDERAL?code=cd&state=st".into(),
        status: 302,
        location: Some("https://of.swu.edu.cn/&ticket=EXCHANGE-TICKET".into()),
        body: Vec::new(),
    });
    queue.push_back(AuthHttpResponse {
        url: "https://of.swu.edu.cn/&ticket=EXCHANGE-TICKET".into(),
        status: 404,
        location: None,
        body: Vec::new(),
    });
    // Token exchange
    queue.push_back(AuthHttpResponse {
        url: "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/exchange-token"
            .into(),
        status: 200,
        location: None,
        body: br#"{"data":"final-bearer-token"}"#.to_vec(),
    });

    let mut session = ScriptedAuthSession::new(move |_req| Ok(queue.pop_front().unwrap()));
    let captcha = MockCaptcha::new(vec![Ok(Some("Ab12".into()))]);

    let token = authenticate_token_with_session(
        &mut session,
        "20260000000",
        "super-secret-pass",
        &captcha,
        3,
        |_| {},
    )
    .unwrap();
    assert_eq!(token, "final-bearer-token");
    assert_eq!(captcha.call_count(), 1);

    let reqs = session.requests();
    let (expected_u, expected_p) =
        des_encrypt_pair("20260000000", "super-secret-pass", "random-value");
    let login_post = reqs
        .iter()
        .find(|r| r.method == "POST" && r.url == "https://idm.swu.edu.cn/am/UI/Login")
        .unwrap();
    let form = login_post.form.as_ref().unwrap();
    assert_eq!(form["IDToken1"], expected_u);
    assert_eq!(form["IDToken2"], expected_p);
    assert_eq!(form["validateCode"], "Ab12");

    let posts: Vec<_> = reqs.iter().filter(|r| r.method == "POST").collect();
    assert_eq!(posts.len(), 2);
    assert_eq!(posts[1].form.as_ref().unwrap()["IDToken1"], "p");

    let expected_cb_code = format!("{}@@hxbeat", transform_ticket("ST-09Az"));
    assert!(reqs.iter().any(|r| {
        r.url
            .starts_with("https://of.swu.edu.cn/cas/oauth/callback/SWU_CAS2_FEDERAL?")
            && r.url
                .contains(&format!("code={}", expected_cb_code.replace('@', "%40")))
    }));
    assert!(reqs.iter().any(|r| {
        r.url
            == "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/exchange-token?token=EXCHANGE-TICKET&remember=true"
    }));
}

#[test]
fn authenticate_token_completes_direct_302_callback_to_office_404_landing() {
    let cases = fixtures();
    let mut queue: VecDeque<AuthHttpResponse> = discovery_responses(&cases).into();
    // Captcha download
    queue.push_back(AuthHttpResponse {
        url: "https://idm.swu.edu.cn/am/validate.code".into(),
        status: 200,
        location: None,
        body: b"PNG-BYTES".to_vec(),
    });
    // Live 2026-12-10+ 7-hop redirect chain after IDM login POST:
    // HOP 0 (POST /am/UI/Login) -> 302 http://idm.swu.edu.cn/am/oauth2/authorize
    queue.push_back(AuthHttpResponse {
        url: "https://idm.swu.edu.cn/am/UI/Login".into(),
        status: 302,
        location: Some("http://idm.swu.edu.cn/am/oauth2/authorize?service=initService".into()),
        body: Vec::new(),
    });
    // HOP 1 (GET https://idm.swu.edu.cn/am/oauth2/authorize) -> 302 uaaap /cas/login
    queue.push_back(AuthHttpResponse {
        url: "https://idm.swu.edu.cn/am/oauth2/authorize?service=initService".into(),
        status: 302,
        location: Some(
            "https://uaaap.swu.edu.cn/cas/login?federalEnable=true&code=IDM-CODE".into(),
        ),
        body: Vec::new(),
    });
    // HOP 2 (GET uaaap /cas/login) -> 302 uaaap /cas/oauth2.0/callbackAuthorize
    queue.push_back(AuthHttpResponse {
        url: "https://uaaap.swu.edu.cn/cas/login?federalEnable=true&code=IDM-CODE".into(),
        status: 302,
        location: Some(
            "https://uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize?ticket=ST-cas-hop".into(),
        ),
        body: Vec::new(),
    });
    // HOP 3 (GET callbackAuthorize) -> 302 directly to of.swu.edu.cn:443 CAS OAuth callback
    queue.push_back(AuthHttpResponse {
        url: "https://uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize?ticket=ST-cas-hop".into(),
        status: 302,
        location: Some(
            "https://of.swu.edu.cn:443/cas/oauth/callback/SWU_CAS2_FEDERAL?code=OC-live&state=0123456789abcdef0123456789abcdef"
                .into(),
        ),
        body: Vec::new(),
    });
    // HOP 4 (GET /cas/oauth/callback/SWU_CAS2_FEDERAL) -> 302 of.swu.edu.cn/cas/login
    queue.push_back(AuthHttpResponse {
        url: "https://of.swu.edu.cn:443/cas/oauth/callback/SWU_CAS2_FEDERAL?code=OC-live&state=0123456789abcdef0123456789abcdef".into(),
        status: 302,
        location: Some("https://of.swu.edu.cn/cas/login?service=https%3A%2F%2Fof.swu.edu.cn%2F&token=T1".into()),
        body: Vec::new(),
    });
    // HOP 5 (GET of.swu.edu.cn/cas/login) -> 302 resolve-cas-return
    queue.push_back(AuthHttpResponse {
        url: "https://of.swu.edu.cn/cas/login?service=https%3A%2F%2Fof.swu.edu.cn%2F&token=T1".into(),
        status: 302,
        location: Some(
            "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/resolve-cas-return?next=https://of.swu.edu.cn/&ticket=ST-direct-404"
                .into(),
        ),
        body: Vec::new(),
    });
    // HOP 6 (GET resolve-cas-return) -> 302 /<ticket-landing>
    queue.push_back(AuthHttpResponse {
        url: "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/resolve-cas-return?next=https://of.swu.edu.cn/&ticket=ST-direct-404".into(),
        status: 302,
        location: Some("https://of.swu.edu.cn/&ticket=ST-direct-404".into()),
        body: Vec::new(),
    });
    // HOP 7 (GET /&ticket=ST-direct-404) -> 404 landing page
    queue.push_back(AuthHttpResponse {
        url: "https://of.swu.edu.cn/&ticket=ST-direct-404".into(),
        status: 404,
        location: None,
        body: Vec::new(),
    });
    // Token exchange directly using ST-direct-404
    queue.push_back(AuthHttpResponse {
        url: "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/exchange-token"
            .into(),
        status: 200,
        location: None,
        body: br#"{"code":200,"data":"direct-bearer-token"}"#.to_vec(),
    });

    let mut session = ScriptedAuthSession::new(move |_req| Ok(queue.pop_front().unwrap()));
    let captcha = MockCaptcha::new(vec![Ok(Some("Ab12".into()))]);

    let token = authenticate_token_with_session(
        &mut session,
        "20260000000",
        "super-secret-pass",
        &captcha,
        3,
        |_| {},
    )
    .unwrap();
    assert_eq!(token, "direct-bearer-token");

    let reqs = session.requests();
    let callback_hits: Vec<_> = reqs
        .iter()
        .filter(|r| r.url.contains("/cas/oauth/callback/SWU_CAS2_FEDERAL"))
        .collect();
    assert_eq!(callback_hits.len(), 1);
    assert!(!callback_hits[0].url.contains("hxbeat"));
    assert!(reqs.iter().any(|r| {
        r.url
            == "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/exchange-token?token=ST-direct-404&remember=true"
    }));
}

#[test]
fn authenticate_token_completes_direct_302_callback_after_identity_selection() {
    let cases = fixtures();
    let mut queue: VecDeque<AuthHttpResponse> = discovery_responses(&cases).into();
    queue.push_back(AuthHttpResponse {
        url: "https://idm.swu.edu.cn/am/validate.code".into(),
        status: 200,
        location: None,
        body: b"PNG-BYTES".to_vec(),
    });
    let identity_html = r#"
        <input name="identityDefault">
        <script>var defaultCodes = "u:本科生;p:研究生";</script>
        <form name="Login" method="post" action="/am/UI/Login">
            <input type="hidden" name="SunQueryParamsString" value="id-sun">
        </form>
    "#;
    queue.push_back(AuthHttpResponse {
        url: "https://idm.swu.edu.cn/am/UI/Login".into(),
        status: 200,
        location: None,
        body: identity_html.as_bytes().to_vec(),
    });
    // Identity POST -> 302 through callbackAuthorize directly to of.swu.edu.cn 404 ticket landing
    queue.push_back(AuthHttpResponse {
        url: "https://idm.swu.edu.cn/am/UI/Login".into(),
        status: 302,
        location: Some(
            "https://uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize?ticket=ST-id-hop".into(),
        ),
        body: Vec::new(),
    });
    queue.push_back(AuthHttpResponse {
        url: "https://uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize?ticket=ST-id-hop".into(),
        status: 302,
        location: Some(
            "https://of.swu.edu.cn/cas/oauth/callback/SWU_CAS2_FEDERAL?code=OC-id&state=0123456789abcdef0123456789abcdef"
                .into(),
        ),
        body: Vec::new(),
    });
    queue.push_back(AuthHttpResponse {
        url: "https://of.swu.edu.cn/cas/oauth/callback/SWU_CAS2_FEDERAL?code=OC-id&state=0123456789abcdef0123456789abcdef".into(),
        status: 302,
        location: Some("https://of.swu.edu.cn/&ticket=ST-id-direct-404".into()),
        body: Vec::new(),
    });
    queue.push_back(AuthHttpResponse {
        url: "https://of.swu.edu.cn/&ticket=ST-id-direct-404".into(),
        status: 404,
        location: None,
        body: Vec::new(),
    });
    queue.push_back(AuthHttpResponse {
        url: "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/exchange-token"
            .into(),
        status: 200,
        location: None,
        body: br#"{"data":"identity-direct-token"}"#.to_vec(),
    });

    let mut session = ScriptedAuthSession::new(move |_req| Ok(queue.pop_front().unwrap()));
    let captcha = MockCaptcha::new(vec![Ok(Some("Ab12".into()))]);

    let token = authenticate_token_with_session(
        &mut session,
        "20260000000",
        "super-secret-pass",
        &captcha,
        3,
        |_| {},
    )
    .unwrap();
    assert_eq!(token, "identity-direct-token");

    let reqs = session.requests();
    let posts: Vec<_> = reqs.iter().filter(|r| r.method == "POST").collect();
    assert_eq!(posts.len(), 2);
    assert_eq!(posts[1].form.as_ref().unwrap()["IDToken1"], "p");
    assert!(reqs.iter().any(|r| {
        r.url
            == "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/exchange-token?token=ST-id-direct-404&remember=true"
    }));
}

#[test]
fn authenticate_token_completes_direct_302_callback_to_fragment_ticket_200() {
    let cases = fixtures();
    let mut queue: VecDeque<AuthHttpResponse> = discovery_responses(&cases).into();
    queue.push_back(AuthHttpResponse {
        url: "https://idm.swu.edu.cn/am/validate.code".into(),
        status: 200,
        location: None,
        body: b"PNG-BYTES".to_vec(),
    });
    queue.push_back(AuthHttpResponse {
        url: "https://idm.swu.edu.cn/am/UI/Login".into(),
        status: 302,
        location: Some(
            "https://of.swu.edu.cn/cas/oauth/callback/SWU_CAS2_FEDERAL?code=OC-frag&state=0123456789abcdef0123456789abcdef"
                .into(),
        ),
        body: Vec::new(),
    });
    queue.push_back(AuthHttpResponse {
        url: "https://of.swu.edu.cn/cas/oauth/callback/SWU_CAS2_FEDERAL?code=OC-frag&state=0123456789abcdef0123456789abcdef".into(),
        status: 302,
        location: Some(
            "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/resolve-cas-return?next=https://of.swu.edu.cn/#/casLogin?from=/appCenter&ticket=ST-frag-200"
                .into(),
        ),
        body: Vec::new(),
    });
    queue.push_back(AuthHttpResponse {
        url: "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/resolve-cas-return?next=https://of.swu.edu.cn/".into(),
        status: 200,
        location: None,
        body: Vec::new(),
    });
    queue.push_back(AuthHttpResponse {
        url: "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/exchange-token"
            .into(),
        status: 200,
        location: None,
        body: br#"{"data":"frag-direct-token"}"#.to_vec(),
    });

    let mut session = ScriptedAuthSession::new(move |_req| Ok(queue.pop_front().unwrap()));
    let captcha = MockCaptcha::new(vec![Ok(Some("Ab12".into()))]);

    let token = authenticate_token_with_session(
        &mut session,
        "20260000000",
        "super-secret-pass",
        &captcha,
        3,
        |_| {},
    )
    .unwrap();
    assert_eq!(token, "frag-direct-token");

    let reqs = session.requests();
    let callback_hits: Vec<_> = reqs
        .iter()
        .filter(|r| r.url.contains("/cas/oauth/callback/SWU_CAS2_FEDERAL"))
        .collect();
    assert_eq!(callback_hits.len(), 1);
    assert!(reqs.iter().any(|r| {
        r.url
            == "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/exchange-token?token=ST-frag-200&remember=true"
    }));
}

#[test]
fn authenticate_token_rejects_mismatched_state_or_unverified_office_404_shortcut() {
    let cases = fixtures();

    // 1. Mismatched OAuth state on /cas/oauth/callback/SWU_CAS2_FEDERAL must abort before fetching callback.
    {
        let mut queue: VecDeque<AuthHttpResponse> = discovery_responses(&cases).into();
        queue.push_back(AuthHttpResponse {
            url: "https://idm.swu.edu.cn/am/validate.code".into(),
            status: 200,
            location: None,
            body: b"PNG".to_vec(),
        });
        queue.push_back(AuthHttpResponse {
            url: "https://idm.swu.edu.cn/am/UI/Login".into(),
            status: 302,
            location: Some(
                "https://of.swu.edu.cn/cas/oauth/callback/SWU_CAS2_FEDERAL?code=OC-bad&state=WRONGSTATE1234567890"
                    .into(),
            ),
            body: Vec::new(),
        });
        let mut session = ScriptedAuthSession::new(move |_| Ok(queue.pop_front().unwrap()));
        let captcha = MockCaptcha::new(vec![Ok(Some("Ab12".into()))]);
        let err =
            authenticate_token_with_session(&mut session, "user", "pass", &captcha, 3, |_| {})
                .unwrap_err();
        assert_eq!(err.reason, AuthFailureReason::OAuthFlowChanged);
        assert!(
            !session
                .requests()
                .iter()
                .any(|r| r.url.contains("/cas/oauth/callback/SWU_CAS2_FEDERAL"))
        );
    }

    // 2. Missing code parameter on /cas/oauth/callback/SWU_CAS2_FEDERAL must abort before fetching callback.
    {
        let mut queue: VecDeque<AuthHttpResponse> = discovery_responses(&cases).into();
        queue.push_back(AuthHttpResponse {
            url: "https://idm.swu.edu.cn/am/validate.code".into(),
            status: 200,
            location: None,
            body: b"PNG".to_vec(),
        });
        queue.push_back(AuthHttpResponse {
            url: "https://idm.swu.edu.cn/am/UI/Login".into(),
            status: 302,
            location: Some(
                "https://of.swu.edu.cn/cas/oauth/callback/SWU_CAS2_FEDERAL?state=0123456789abcdef0123456789abcdef"
                    .into(),
            ),
            body: Vec::new(),
        });
        let mut session = ScriptedAuthSession::new(move |_| Ok(queue.pop_front().unwrap()));
        let captcha = MockCaptcha::new(vec![Ok(Some("Ab12".into()))]);
        let err =
            authenticate_token_with_session(&mut session, "user", "pass", &captcha, 3, |_| {})
                .unwrap_err();
        assert_eq!(err.reason, AuthFailureReason::OAuthFlowChanged);
        assert!(
            !session
                .requests()
                .iter()
                .any(|r| r.url.contains("/cas/oauth/callback/SWU_CAS2_FEDERAL"))
        );
    }

    // 3. Direct 404 landing on of.swu.edu.cn without traversing verified CAS OAuth callback must fail closed.
    {
        let mut queue: VecDeque<AuthHttpResponse> = discovery_responses(&cases).into();
        queue.push_back(AuthHttpResponse {
            url: "https://idm.swu.edu.cn/am/validate.code".into(),
            status: 200,
            location: None,
            body: b"PNG".to_vec(),
        });
        queue.push_back(AuthHttpResponse {
            url: "https://idm.swu.edu.cn/am/UI/Login".into(),
            status: 302,
            location: Some("https://of.swu.edu.cn/&ticket=ST-unverified".into()),
            body: Vec::new(),
        });
        queue.push_back(AuthHttpResponse {
            url: "https://of.swu.edu.cn/&ticket=ST-unverified".into(),
            status: 404,
            location: None,
            body: Vec::new(),
        });
        let mut session = ScriptedAuthSession::new(move |_| Ok(queue.pop_front().unwrap()));
        let captcha = MockCaptcha::new(vec![Ok(Some("Ab12".into()))]);
        let err =
            authenticate_token_with_session(&mut session, "user", "pass", &captcha, 3, |_| {})
                .unwrap_err();
        assert_eq!(err.reason, AuthFailureReason::NetworkError);
    }
}

#[test]
fn authenticate_token_retries_captcha_reject_and_fails_fast_on_creds_cancel_or_oversize() {
    let cases = fixtures();

    // 1. Explicit credential rejection does NOT retry even when max_login_attempts == 3.
    {
        let mut queue: VecDeque<AuthHttpResponse> = discovery_responses(&cases).into();
        queue.push_back(AuthHttpResponse {
            url: "https://idm.swu.edu.cn/am/validate.code".into(),
            status: 200,
            location: None,
            body: b"IMG".to_vec(),
        });
        queue.push_back(AuthHttpResponse {
            url: "https://idm.swu.edu.cn/am/UI/Login".into(),
            status: 200,
            location: None,
            body: "用户名或密码错误 SECRET_BODY_LEAK".as_bytes().to_vec(),
        });
        let mut session = ScriptedAuthSession::new(move |_| Ok(queue.pop_front().unwrap()));
        let captcha = MockCaptcha::new(vec![Ok(Some("Ab12".into()))]);
        let err = authenticate_token_with_session(
            &mut session,
            "user",
            "SECRET_PASS_LEAK",
            &captcha,
            3,
            |_| {},
        )
        .unwrap_err();
        assert_eq!(err.reason, AuthFailureReason::CredentialRejected);
        assert_eq!(captcha.call_count(), 1);
        assert!(!format!("{err} {err:?}").contains("SECRET_"));
    }

    // 2. Server captcha rejection retries with fresh captcha and succeeds on attempt 2.
    {
        let mut queue: VecDeque<AuthHttpResponse> = discovery_responses(&cases).into();
        // Attempt 1
        queue.push_back(AuthHttpResponse {
            url: "https://idm.swu.edu.cn/am/validate.code".into(),
            status: 200,
            location: None,
            body: b"IMG1".to_vec(),
        });
        queue.push_back(AuthHttpResponse {
            url: "https://idm.swu.edu.cn/am/UI/Login".into(),
            status: 200,
            location: None,
            body: "验证码错误".as_bytes().to_vec(),
        });
        // Attempt 2 -> direct 302 to callbackAuthorize 412
        queue.push_back(AuthHttpResponse {
            url: "https://idm.swu.edu.cn/am/validate.code".into(),
            status: 200,
            location: None,
            body: b"IMG2".to_vec(),
        });
        queue.push_back(AuthHttpResponse {
            url: "https://idm.swu.edu.cn/am/UI/Login".into(),
            status: 302,
            location: Some(
                "https://uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize?ticket=ST-2".into(),
            ),
            body: Vec::new(),
        });
        queue.push_back(AuthHttpResponse {
            url: "https://uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize?ticket=ST-2".into(),
            status: 412,
            location: None,
            body: Vec::new(),
        });
        queue.push_back(AuthHttpResponse {
            url: "https://of.swu.edu.cn/cas/oauth/callback/SWU_CAS2_FEDERAL?code=c&state=s".into(),
            status: 302,
            location: Some("https://of.swu.edu.cn/&ticket=TOK-2".into()),
            body: Vec::new(),
        });
        queue.push_back(AuthHttpResponse {
            url: "https://of.swu.edu.cn/&ticket=TOK-2".into(),
            status: 404,
            location: None,
            body: Vec::new(),
        });
        queue.push_back(AuthHttpResponse {
            url:
                "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/exchange-token"
                    .into(),
            status: 200,
            location: None,
            body: br#"{"data":"tok-retry-ok"}"#.to_vec(),
        });

        let mut sleeps = Vec::new();
        let mut session = ScriptedAuthSession::new(move |_| Ok(queue.pop_front().unwrap()));
        let captcha = MockCaptcha::new(vec![Ok(Some("1111".into())), Ok(Some("2222".into()))]);
        let tok = authenticate_token_with_session(&mut session, "user", "pass", &captcha, 3, |d| {
            sleeps.push(d)
        })
        .unwrap();
        assert_eq!(tok, "tok-retry-ok");
        assert_eq!(captcha.call_count(), 2);
        assert_eq!(sleeps, vec![Duration::from_secs(1)]);
    }

    // 3. Captcha provider cancellation (None) terminates immediately with CaptchaFailed.
    {
        let mut queue: VecDeque<AuthHttpResponse> = discovery_responses(&cases).into();
        queue.push_back(AuthHttpResponse {
            url: "https://idm.swu.edu.cn/am/validate.code".into(),
            status: 200,
            location: None,
            body: b"IMG".to_vec(),
        });
        let mut session = ScriptedAuthSession::new(move |_| Ok(queue.pop_front().unwrap()));
        let captcha = MockCaptcha::new(vec![Ok(None)]);
        let err =
            authenticate_token_with_session(&mut session, "user", "pass", &captcha, 3, |_| {})
                .unwrap_err();
        assert_eq!(err.reason, AuthFailureReason::CaptchaFailed);
        assert_eq!(captcha.call_count(), 1);
    }

    // 4. Captcha redirect or >1MiB image aborts before invoking provider.
    for bad_captcha in [
        AuthHttpResponse {
            url: "https://idm.swu.edu.cn/am/validate.code".into(),
            status: 302,
            location: Some("https://untrusted.invalid/x".into()),
            body: Vec::new(),
        },
        AuthHttpResponse {
            url: "https://idm.swu.edu.cn/am/validate.code".into(),
            status: 200,
            location: None,
            body: vec![0u8; MAX_CAPTCHA_BYTES + 1],
        },
    ] {
        let mut queue: VecDeque<AuthHttpResponse> = discovery_responses(&cases).into();
        queue.push_back(bad_captcha);
        let mut session = ScriptedAuthSession::new(move |_| Ok(queue.pop_front().unwrap()));
        let captcha = MockCaptcha::new(vec![]);
        let err =
            authenticate_token_with_session(&mut session, "user", "pass", &captcha, 3, |_| {})
                .unwrap_err();
        assert_eq!(err.reason, AuthFailureReason::OAuthFlowChanged);
        assert_eq!(captcha.call_count(), 0);
    }

    assert_eq!(
        validate_login_result_text("密码错误"),
        Err(AuthError::from(AuthFailureReason::CredentialRejected))
    );
    assert_eq!(
        validate_login_result_text("validateCode invalid"),
        Err(AuthError::from(AuthFailureReason::CaptchaFailed))
    );
}

#[test]
fn session_cookie_jar_scopes_by_host_path_and_secure_flag() {
    let mut jar = SessionCookieJar::default();
    let idm_login = url::Url::parse("https://idm.swu.edu.cn/am/UI/Login").unwrap();
    let idm_captcha = url::Url::parse("https://idm.swu.edu.cn/am/validate.code").unwrap();
    let idm_other = url::Url::parse("https://idm.swu.edu.cn/other").unwrap();
    let idm_http = url::Url::parse("http://idm.swu.edu.cn/am/UI/Login").unwrap();
    let of_url = url::Url::parse("https://of.swu.edu.cn/cas/login").unwrap();

    jar.store_from_header(&idm_login, "JSESSIONID=abc123; Path=/am; Secure; HttpOnly");
    jar.store_from_header(&idm_login, "THEME=light; Path=/");

    let header = jar.cookie_header(&idm_captcha).unwrap();
    assert!(header.contains("JSESSIONID=abc123"));
    assert!(header.contains("THEME=light"));

    // Different path excludes /am cookie.
    assert_eq!(
        jar.cookie_header(&idm_other).as_deref(),
        Some("THEME=light")
    );
    // Non-HTTPS excludes Secure cookie.
    assert_eq!(jar.cookie_header(&idm_http).as_deref(), Some("THEME=light"));
    // Different host never sees IDM cookies.
    assert!(jar.cookie_header(&of_url).is_none());

    // Max-Age=0 deletes cookie.
    jar.store_from_header(&idm_login, "JSESSIONID=; Path=/am; Max-Age=0");
    assert_eq!(
        jar.cookie_header(&idm_captcha).as_deref(),
        Some("THEME=light")
    );
}

#[cfg(feature = "test-hooks")]
mod loopback_submit_and_fallback {
    use super::*;
    use std::collections::BTreeMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::thread;

    use serde_json::json;
    use swu_core::api_models::{DormitoryInfo, JsonId};
    use swu_core::client::{ClientError, HttpSwuClient, SwuApiClient};
    use swu_core::coordinate_history::{CoordinateHistoryStore, CoordinateSource, HistoryError};
    use swu_core::geocoding::Coordinates;

    struct MemoryHistory {
        records: Mutex<BTreeMap<String, (Coordinates, CoordinateSource)>>,
    }

    impl MemoryHistory {
        fn new() -> Self {
            Self {
                records: Mutex::new(BTreeMap::new()),
            }
        }
    }

    impl CoordinateHistoryStore for MemoryHistory {
        fn load_latest(&self, building: &str) -> Option<Coordinates> {
            self.records
                .lock()
                .unwrap()
                .get(building.trim())
                .map(|(c, _)| *c)
        }

        fn record(
            &self,
            building: &str,
            coords: Coordinates,
            source: CoordinateSource,
        ) -> Result<(), HistoryError> {
            self.records
                .lock()
                .unwrap()
                .insert(building.trim().to_owned(), (coords, source));
            Ok(())
        }
    }

    fn spawn_stub(
        responses: Vec<String>,
    ) -> (
        std::net::SocketAddr,
        thread::JoinHandle<Vec<(String, String)>>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let mut seen = Vec::new();
            for reply in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let mut size = 0usize;
                loop {
                    let mut h = String::new();
                    reader.read_line(&mut h).unwrap();
                    if h.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                        size = v.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0u8; size];
                reader.read_exact(&mut body).unwrap();
                seen.push((line, String::from_utf8(body).unwrap()));
                let _ = stream.write_all(reply.as_bytes());
            }
            seen
        });
        (addr, handle)
    }

    fn json_ok(body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[test]
    fn submit_checkin_form_posts_exact_wire_shape_and_maps_status_codes() {
        let (addr, server) = spawn_stub(vec![
            json_ok(r#"{"code":200,"success":true}"#),
            "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 10\r\nConnection: close\r\n\r\nSECRET_503"
                .into(),
            "HTTP/1.1 401 Unauthorized\r\nContent-Length: 10\r\nConnection: close\r\n\r\nSECRET_401"
                .into(),
        ]);
        let client =
            HttpSwuClient::for_loopback("sentinel-token", Duration::from_secs(3), addr).unwrap();

        let payload = json!({"id": "rec-1", "formId": "form-9"});
        let res = client
            .submit_checkin_form(&JsonId::Str("form-9".into()), &payload)
            .unwrap();
        assert_eq!(res["code"], 200);

        let err503 = client
            .submit_checkin_form(&JsonId::Int(42), &payload)
            .unwrap_err();
        assert_eq!(err503, ClientError::HttpStatus(503));
        assert!(err503.is_transient());
        assert!(!format!("{err503} {err503:?}").contains("SECRET_503"));

        let err401 = client
            .submit_checkin_form(&JsonId::Int(42), &payload)
            .unwrap_err();
        assert_eq!(err401, ClientError::SessionExpired);

        let reqs = server.join().unwrap();
        assert!(
            reqs[0].0.starts_with(
                "POST /gateway/fighter-baida/api/form-instance/save?formId=form-9&isSubmitProcess=false "
            )
        );
        assert_eq!(serde_json::from_str::<Value>(&reqs[0].1).unwrap(), payload);
        assert!(reqs[1].0.starts_with(
            "POST /gateway/fighter-baida/api/form-instance/save?formId=42&isSubmitProcess=false "
        ));
    }

    #[test]
    fn dormitory_three_tier_fallback_school_then_map_then_history() {
        let school_ok = json_ok(
            r#"{"data":{"columnList":[{"prop":"qddz","latitude":29.82,"longitude":106.42},{"prop":"qsqddd","value":"橘园三舍"},{"prop":"qdbj","value":"301"}]}}"#,
        );
        let missing_coords = json_ok(
            r#"{"data":{"columnList":[{"prop":"qsqddd","value":"橘园三舍"},{"prop":"qdbj","value":"301"}]}}"#,
        );
        let (addr, server) = spawn_stub(vec![school_ok, missing_coords.clone(), missing_coords]);

        let history = Arc::new(MemoryHistory::new());
        let map_calls = Arc::new(Mutex::new(0usize));
        let map_calls_ref = Arc::clone(&map_calls);

        let client = HttpSwuClient::for_loopback("tok", Duration::from_secs(3), addr)
            .unwrap()
            .with_coordinate_history(history.clone())
            .with_coordinate_resolver(move |_building, _timeout| {
                let mut calls = map_calls_ref.lock().unwrap();
                *calls += 1;
                if *calls == 1 {
                    Ok(Coordinates {
                        latitude: 29.825,
                        longitude: 106.425,
                    })
                } else {
                    Err(swu_core::api_models::DormitorySchemaError)
                }
            });

        // Tier 1: School coordinates -> recorded as School.
        let d1: DormitoryInfo = client.get_dormitory_info().unwrap();
        assert_eq!((d1.latitude, d1.longitude), (29.82, 106.42));
        assert!(history.records.lock().unwrap()["橘园三舍"].1 == CoordinateSource::School);

        // Tier 2: Missing school coords -> map resolver -> recorded as Map.
        let d2 = client.get_dormitory_info().unwrap();
        assert_eq!((d2.latitude, d2.longitude), (29.825, 106.425));
        assert!(history.records.lock().unwrap()["橘园三舍"].1 == CoordinateSource::Map);

        // Tier 3: Missing school coords & map resolver error -> history fallback returns last saved coords!
        let d3 = client.get_dormitory_info().unwrap();
        assert_eq!((d3.latitude, d3.longitude), (29.825, 106.425));
        assert_eq!(d3.building, "橘园三舍");
        assert_eq!(d3.room, "301");

        server.join().unwrap();
    }
}
