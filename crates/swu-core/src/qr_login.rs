//! DingTalk QR-code and SWU office CAS-cookie authentication flows.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::auth::{AuthError, AuthFailureReason};
use crate::login::{
    AuthHttpSession, MAX_AUTH_RESPONSE_BYTES, ReqwestAuthSession, exchange_st_for_token,
    parse_office_cas_cookies, session_get, session_get_with_headers, session_post_with_headers,
};
use crate::oauth_flow::{
    AuthStatusError, CAS_SERVICE_URL, DINGTALK_LOGIN_HOST, DINGTALK_LOGIN_URL, DINGTALK_OAPI_HOST,
    DINGTALK_QRCOMMIT_PATH, DINGTALK_SNS_AUTH_PATH, OAuthDiscoveryDetail, extract_ticket_from_url,
    is_redirect_status_code, resolve_relative_https_location, validate_cas_callback_response,
    validate_dingtalk_qrconnect_url, validate_dingtalk_redirect_hop,
    validate_dingtalk_sns_authorize_url, validate_office_cookie_redirect_hop,
};

/// Hard cap matching SWU CAS OAuth state lifetime (~3 min on `of.swu.edu.cn`).
pub const MAX_QR_LIFETIME_SECS: u64 = 120;

const OFFICE_HOST: &str = "of.swu.edu.cn";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QrLoginError {
    DiscoveryFailed,
    GenerateFailed,
    Expired,
    Cancelled,
    CallbackRejected,
    UntrustedRedirect,
    TokenExchangeFailed,
    NetworkError,
}

impl fmt::Display for QrLoginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::DiscoveryFailed => "获取钉钉扫码登录参数失败",
            Self::GenerateFailed => "生成钉钉登录二维码失败",
            Self::Expired => "钉钉登录二维码已过期，请重新获取",
            Self::Cancelled => "已取消钉钉扫码登录",
            Self::CallbackRejected => "钉钉扫码认证回调失败或被拒绝",
            Self::UntrustedRedirect => "钉钉认证重定向地址不受信任",
            Self::TokenExchangeFailed => "钉钉认证令牌交换失败",
            Self::NetworkError => "钉钉扫码登录网络请求失败",
        })
    }
}

impl std::error::Error for QrLoginError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum QrLoginEvent {
    QrReady {
        qr_url: String,
        expires_in_secs: u64,
    },
    ScannedAwaitingConfirm,
    ExchangingToken,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QrLoginConfig {
    pub timeout: Duration,
    pub poll_timeout: Duration,
    pub max_redirects: usize,
}

impl Default for QrLoginConfig {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(MAX_QR_LIFETIME_SECS),
            poll_timeout: Duration::from_secs(20),
            max_redirects: 10,
        }
    }
}

fn is_transient_http(status: u16) -> bool {
    matches!(status, 408 | 425 | 429 | 500..=599)
}

fn map_auth_err(err: AuthError, fallback: QrLoginError) -> QrLoginError {
    if err.reason == AuthFailureReason::NetworkError {
        QrLoginError::NetworkError
    } else {
        fallback
    }
}

fn is_valid_qr_code(code: &str) -> bool {
    !code.is_empty() && code.len() <= 512 && code.bytes().all(|b| b.is_ascii_graphic())
}

/// Authenticate via DingTalk QR-code login using an injectable HTTP session.
pub fn authenticate_dingtalk_qr_with_session<F>(
    session: &mut dyn AuthHttpSession,
    config: QrLoginConfig,
    cancel: &AtomicBool,
    mut on_event: F,
) -> Result<String, QrLoginError>
where
    F: FnMut(QrLoginEvent),
{
    if cancel.load(Ordering::Acquire) {
        return Err(QrLoginError::Cancelled);
    }

    let effective_timeout = config.timeout.clamp(
        Duration::from_secs(1),
        Duration::from_secs(MAX_QR_LIFETIME_SECS),
    );
    let expires_in_secs = effective_timeout.as_secs();
    let deadline = Instant::now() + effective_timeout;

    // Step 1: Discover DingTalk OAuth parameters from SWU office CAS.
    let entry_query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("service", CAS_SERVICE_URL)
        .finish();
    let entry_url = format!("{DINGTALK_LOGIN_URL}?{entry_query}");
    let resp = session_get(session, &entry_url, MAX_AUTH_RESPONSE_BYTES)
        .map_err(|e| map_auth_err(e, QrLoginError::DiscoveryFailed))?;
    if cancel.load(Ordering::Acquire) {
        return Err(QrLoginError::Cancelled);
    }
    if resp.status != 302 {
        return Err(if is_transient_http(resp.status) {
            QrLoginError::NetworkError
        } else {
            QrLoginError::DiscoveryFailed
        });
    }
    let qrconnect_url =
        resolve_relative_https_location(&resp.url, resp.location.as_deref(), &[OFFICE_HOST])
            .map_err(|_| QrLoginError::DiscoveryFailed)?;
    let params = validate_dingtalk_qrconnect_url(&qrconnect_url)
        .map_err(|_| QrLoginError::DiscoveryFailed)?;

    // Step 2: Generate DingTalk QR code and notify caller.
    if cancel.load(Ordering::Acquire) {
        return Err(QrLoginError::Cancelled);
    }
    let gen_query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("bizScene", "http_third_party")
        .append_pair("sceneId", &params.appid)
        .finish();
    let generate_url = format!("https://{DINGTALK_LOGIN_HOST}/user/qrcode/generate?{gen_query}");
    let mut gen_headers = BTreeMap::new();
    gen_headers.insert(
        "Referer".to_owned(),
        format!("https://{DINGTALK_LOGIN_HOST}/login/qrcode.htm"),
    );
    let resp =
        session_get_with_headers(session, &generate_url, gen_headers, MAX_AUTH_RESPONSE_BYTES)
            .map_err(|e| map_auth_err(e, QrLoginError::GenerateFailed))?;
    if cancel.load(Ordering::Acquire) {
        return Err(QrLoginError::Cancelled);
    }
    if resp.status != 200 {
        return Err(if is_transient_http(resp.status) {
            QrLoginError::NetworkError
        } else {
            QrLoginError::GenerateFailed
        });
    }
    let gen_payload: Value =
        serde_json::from_slice(&resp.body).map_err(|_| QrLoginError::GenerateFailed)?;
    if gen_payload.get("success").and_then(Value::as_bool) != Some(true) {
        return Err(QrLoginError::GenerateFailed);
    }
    let qr_code = gen_payload
        .get("result")
        .and_then(Value::as_str)
        .filter(|code| is_valid_qr_code(code))
        .ok_or(QrLoginError::GenerateFailed)?;

    let goto_query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("appid", &params.appid)
        .append_pair("response_type", "code")
        .append_pair("scope", "snsapi_login")
        .append_pair("state", &params.state)
        .append_pair("redirect_uri", &params.redirect_uri)
        .finish();
    let goto = format!("https://{DINGTALK_OAPI_HOST}{DINGTALK_SNS_AUTH_PATH}?{goto_query}");

    let qr_query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("showmenu", "false")
        .append_pair("code", qr_code)
        .append_pair("appid", &params.appid)
        .append_pair("redirect_uri", &params.redirect_uri)
        .finish();
    let qr_url = format!("https://{DINGTALK_OAPI_HOST}{DINGTALK_QRCOMMIT_PATH}?{qr_query}");

    on_event(QrLoginEvent::QrReady {
        qr_url,
        expires_in_secs,
    });

    // Step 3: Poll DingTalk until scan confirmation, expiration, or cancellation.
    let poll_url = format!("https://{DINGTALK_LOGIN_HOST}/login/login_with_qr");
    let mut poll_headers = BTreeMap::new();
    poll_headers.insert(
        "Origin".to_owned(),
        format!("https://{DINGTALK_LOGIN_HOST}"),
    );
    poll_headers.insert(
        "Referer".to_owned(),
        format!("https://{DINGTALK_LOGIN_HOST}/login/qrcode.htm"),
    );
    poll_headers.insert("X-Requested-With".to_owned(), "XMLHttpRequest".to_owned());

    let mut poll_form = BTreeMap::new();
    poll_form.insert("qrCode".to_owned(), qr_code.to_owned());
    poll_form.insert("goto".to_owned(), goto.clone());
    poll_form.insert("pdmToken".to_owned(), String::new());
    poll_form.insert("bizScene".to_owned(), "http_third_party".to_owned());
    poll_form.insert("sceneId".to_owned(), params.appid.clone());

    let mut emitted_scanned = false;
    let login_tmp_code = loop {
        if cancel.load(Ordering::Acquire) {
            return Err(QrLoginError::Cancelled);
        }
        let poll_started = Instant::now();
        if poll_started >= deadline {
            return Err(QrLoginError::Expired);
        }

        let resp =
            session_post_with_headers(session, &poll_url, poll_headers.clone(), poll_form.clone())
                .map_err(|e| map_auth_err(e, QrLoginError::CallbackRejected))?;

        if cancel.load(Ordering::Acquire) {
            return Err(QrLoginError::Cancelled);
        }
        if resp.status != 200 {
            return Err(if is_transient_http(resp.status) {
                QrLoginError::NetworkError
            } else {
                QrLoginError::CallbackRejected
            });
        }

        let payload: Value =
            serde_json::from_slice(&resp.body).map_err(|_| QrLoginError::CallbackRejected)?;
        if payload.get("success").and_then(Value::as_bool) == Some(true) {
            let data = payload
                .get("data")
                .and_then(Value::as_str)
                .ok_or(QrLoginError::CallbackRejected)?;
            let code = validate_dingtalk_sns_authorize_url(data, &params.appid, &params.state)
                .map_err(|_| QrLoginError::CallbackRejected)?;
            break code;
        }

        match payload.get("code").and_then(Value::as_str) {
            Some("11021") => {}
            Some("11041") => {
                if !emitted_scanned {
                    on_event(QrLoginEvent::ScannedAwaitingConfirm);
                    emitted_scanned = true;
                }
            }
            Some("11019") => return Err(QrLoginError::Expired),
            _ => return Err(QrLoginError::CallbackRejected),
        }

        if cancel.load(Ordering::Acquire) {
            return Err(QrLoginError::Cancelled);
        }
        if poll_started.elapsed() < Duration::from_millis(200) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(QrLoginError::Expired);
            }
            std::thread::sleep(remaining.min(Duration::from_millis(50)));
        }
    };

    // Step 4: Follow strictly validated DingTalk -> SWU office CAS redirect chain.
    if cancel.load(Ordering::Acquire) {
        return Err(QrLoginError::Cancelled);
    }
    on_event(QrLoginEvent::ExchangingToken);
    if cancel.load(Ordering::Acquire) {
        return Err(QrLoginError::Cancelled);
    }

    let tmp_query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("loginTmpCode", &login_tmp_code)
        .finish();
    let start_url = format!("{goto}&{tmp_query}");
    let mut resp = session_get(session, &start_url, MAX_AUTH_RESPONSE_BYTES)
        .map_err(|e| map_auth_err(e, QrLoginError::CallbackRejected))?;

    for _ in 0..config.max_redirects {
        if !is_redirect_status_code(resp.status) {
            break;
        }
        if cancel.load(Ordering::Acquire) {
            return Err(QrLoginError::Cancelled);
        }
        let next_url = resolve_relative_https_location(
            &resp.url,
            resp.location.as_deref(),
            &[DINGTALK_OAPI_HOST, OFFICE_HOST],
        )
        .map_err(|e| match e.detail {
            Some(OAuthDiscoveryDetail::UnexpectedResponse) => QrLoginError::CallbackRejected,
            _ => QrLoginError::UntrustedRedirect,
        })?;
        validate_dingtalk_redirect_hop(&next_url, &params.state)
            .map_err(|_| QrLoginError::UntrustedRedirect)?;
        resp = session_get(session, &next_url, MAX_AUTH_RESPONSE_BYTES)
            .map_err(|e| map_auth_err(e, QrLoginError::CallbackRejected))?;
    }

    if is_redirect_status_code(resp.status) {
        return Err(QrLoginError::CallbackRejected);
    }
    if let Err(AuthStatusError::HttpStatus(code)) =
        validate_cas_callback_response(resp.status, &resp.url)
    {
        return Err(if is_transient_http(code) {
            QrLoginError::NetworkError
        } else {
            QrLoginError::CallbackRejected
        });
    }
    let ticket_st = extract_ticket_from_url(&resp.url).ok_or(QrLoginError::CallbackRejected)?;

    // Step 5: Exchange CAS service ticket for `fighter-auth-token`.
    exchange_st_for_token(session, &ticket_st)
        .map_err(|e| map_auth_err(e, QrLoginError::TokenExchangeFailed))
}

/// Execute the DingTalk QR-code login flow over HTTPS and return a bearer token.
pub fn authenticate_dingtalk_qr<F>(
    config: QrLoginConfig,
    cancel: &AtomicBool,
    on_event: F,
) -> Result<String, QrLoginError>
where
    F: FnMut(QrLoginEvent),
{
    let timeout = config.poll_timeout.max(Duration::from_secs(1));
    let mut session = ReqwestAuthSession::new(timeout).map_err(|_| QrLoginError::NetworkError)?;
    authenticate_dingtalk_qr_with_session(&mut session, config, cancel, on_event)
}

/// Exchange pasted `of.swu.edu.cn` CAS cookies for a bearer token using an injectable HTTP session.
pub fn authenticate_with_cas_cookie_with_session(
    session: &mut dyn AuthHttpSession,
    raw_cookie_header: &str,
) -> Result<String, AuthError> {
    let pairs = parse_office_cas_cookies(raw_cookie_header)?;
    session.seed_office_cas_cookies(&pairs);

    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("service", CAS_SERVICE_URL)
        .finish();
    let login_url = format!("https://{OFFICE_HOST}/cas/login?{query}");
    let mut resp = session_get(session, &login_url, MAX_AUTH_RESPONSE_BYTES)?;

    for _ in 0..10 {
        if !is_redirect_status_code(resp.status) {
            break;
        }
        let next_url =
            resolve_relative_https_location(&resp.url, resp.location.as_deref(), &[OFFICE_HOST])
                .map_err(|e| AuthError::from(e.reason))?;
        validate_office_cookie_redirect_hop(&next_url).map_err(|e| AuthError::from(e.reason))?;
        resp = session_get(session, &next_url, MAX_AUTH_RESPONSE_BYTES)?;
    }

    if is_redirect_status_code(resp.status) {
        return Err(AuthError::from(AuthFailureReason::OAuthFlowChanged));
    }

    if let Err(AuthStatusError::HttpStatus(code)) =
        validate_cas_callback_response(resp.status, &resp.url)
    {
        return Err(AuthError::from(if is_transient_http(code) {
            AuthFailureReason::NetworkError
        } else if matches!(code, 401 | 403) {
            AuthFailureReason::CredentialRejected
        } else {
            AuthFailureReason::TicketFailed
        }));
    }

    let Some(ticket_st) = extract_ticket_from_url(&resp.url) else {
        return Err(AuthError::from(if resp.status == 200 {
            AuthFailureReason::CredentialRejected
        } else {
            AuthFailureReason::TicketFailed
        }));
    };

    exchange_st_for_token(session, &ticket_st)
}

/// Exchange pasted `of.swu.edu.cn` CAS cookies over HTTPS and return a bearer token.
pub fn authenticate_with_cas_cookie(
    raw_cookie_header: &str,
    timeout: Duration,
) -> Result<String, AuthError> {
    let _ = parse_office_cas_cookies(raw_cookie_header)?;
    let mut session = ReqwestAuthSession::new(timeout)?;
    authenticate_with_cas_cookie_with_session(&mut session, raw_cookie_header)
}
