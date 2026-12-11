//! SWU unified-identity login: OAuth/CAS discovery, captcha, and token exchange.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt;
use std::io::Read;
use std::time::Duration;

use chrono::{DateTime, Duration as ChronoDuration, TimeZone, Utc};
use reqwest::blocking::{Client, ClientBuilder};
use reqwest::header::{COOKIE, HOST, HeaderName, HeaderValue, LOCATION, SET_COOKIE};
use serde_json::Value;
use url::Url;

use crate::auth::{AuthError, AuthFailureReason};
use crate::des::des_encrypt_pair;
use crate::identity::{choose_identity_code, identity_selection_data};
use crate::oauth_flow::{
    AuthRedirectTarget, CAS_LOGIN_ENTRY_URL, OAuthDiscoveryDetail, OAuthDiscoveryError, OAuthFlow,
    TRUSTED_SWU_HOSTS, build_cas_callback_url, build_idm_authorize_url, build_login_form_data,
    describe_auth_response, discover_federated_cas_login_url,
    extract_cas_authorize_ticket_from_url, extract_office_ticket_from_url, extract_ticket_from_url,
    parse_login_form, resolve_auth_chain_hop, resolve_legacy_idm_login_redirect,
    resolve_trusted_redirect, validate_cas_callback_response, validate_cas_login_url,
    validate_cas_oauth_callback_hop, validate_idm_login_response, validate_idm_login_url,
    validate_oauth_authorize_url, validate_trusted_swu_url,
};

pub const TOKEN_EXCHANGE_URL: &str =
    "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/exchange-token";
pub const AUTH_USER_AGENT: &str = concat!("swu-checkin/", env!("CARGO_PKG_VERSION"));
pub const MAX_CAPTCHA_BYTES: usize = 1024 * 1024;
pub const MAX_AUTH_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_AUTH_REDIRECTS: usize = 12;

const CREDENTIAL_REJECTION_MARKERS: &[&str] =
    &["用户名或密码", "账号或密码", "用户名密码错误", "密码错误"];
const CAPTCHA_REJECTION_MARKERS: &[&str] = &[
    "验证码错误",
    "验证码不正确",
    "动态口令验证失败",
    "validateCode",
];

fn debug_auth_enabled() -> bool {
    std::env::var_os("SWUDK_DEBUG_CREDENTIALS").as_deref() == Some(OsStr::new("1"))
}

fn debug_auth_log(message: &str) {
    if debug_auth_enabled() {
        eprintln!("[DEBUG] {message}");
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CaptchaProviderError;

impl fmt::Display for CaptchaProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("验证码处理失败")
    }
}

impl std::error::Error for CaptchaProviderError {}

/// Image-only challenge solver; receives only raw image bytes, never credentials or session state.
pub trait CaptchaProvider: Send + Sync {
    fn solve(&self, image_bytes: &[u8]) -> Result<Option<String>, CaptchaProviderError>;

    /// Whether an implausible answer should retry with a fresh challenge image (OCR mode).
    /// Manual/interactive providers return false so cancellation or invalid input fails immediately.
    fn retry_on_implausible(&self) -> bool {
        false
    }
}

pub fn is_plausible_captcha(value: &str) -> bool {
    value.len() >= 3 && value.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Ask the caller's user interface once. Cancellation ends this challenge.
pub fn manual_captcha(
    image: &[u8],
    prompt: impl FnOnce(&[u8]) -> Option<String>,
) -> Result<String, AuthError> {
    if image.is_empty() || image.len() > MAX_CAPTCHA_BYTES {
        return Err(AuthFailureReason::CaptchaFailed.into());
    }
    prompt(image)
        .filter(|value| is_plausible_captcha(value))
        .ok_or_else(|| AuthFailureReason::CaptchaFailed.into())
}

/// Transform SWU's CAS ticket before invoking the callback endpoint.
///
/// Digits: +5 mod 10; uppercase ASCII: +10 mod 26; lowercase ASCII: +15 mod 26;
/// `-`, `:`, `/` and all other characters are preserved unchanged.
pub fn transform_ticket(ticket: &str) -> String {
    ticket
        .chars()
        .map(|ch| match ch {
            '-' | ':' | '/' => ch,
            '0'..='9' => char::from(b'0' + ((ch as u8 - b'0' + 5) % 10)),
            'A'..='Z' => char::from(b'A' + ((ch as u8 - b'A' + 10) % 26)),
            'a'..='z' => char::from(b'a' + ((ch as u8 - b'a' + 15) % 26)),
            other => other,
        })
        .collect()
}

/// Classify explicit server-side login rejection without exposing raw HTML.
pub fn validate_login_result_text(html: &str) -> Result<(), AuthError> {
    if CREDENTIAL_REJECTION_MARKERS
        .iter()
        .any(|marker| html.contains(marker))
    {
        return Err(AuthError::from(AuthFailureReason::CredentialRejected));
    }
    if CAPTCHA_REJECTION_MARKERS
        .iter()
        .any(|marker| html.contains(marker))
    {
        return Err(AuthError::from(AuthFailureReason::CaptchaFailed));
    }
    Ok(())
}

/// Minimal host/path/Secure-scoped cookie store restricted to trusted SWU hosts.
#[derive(Default)]
pub struct SessionCookieJar {
    cookies: Vec<StoredCookie>,
}

struct StoredCookie {
    name: String,
    value: String,
    domain: String,
    host_only: bool,
    path: String,
    secure: bool,
    expires_at: Option<DateTime<Utc>>,
}

impl fmt::Debug for SessionCookieJar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionCookieJar").finish_non_exhaustive()
    }
}

fn default_cookie_path(request_path: &str) -> String {
    if !request_path.starts_with('/') {
        return "/".to_owned();
    }
    match request_path.rfind('/') {
        Some(0) | None => "/".to_owned(),
        Some(pos) => request_path[..pos].to_owned(),
    }
}

fn path_matches(request_path: &str, cookie_path: &str) -> bool {
    if request_path == cookie_path || cookie_path == "/" {
        return true;
    }
    if cookie_path.ends_with('/') {
        request_path.starts_with(cookie_path)
    } else {
        request_path
            .strip_prefix(cookie_path)
            .is_some_and(|rest| rest.starts_with('/'))
    }
}

fn domain_matches(request_host: &str, cookie_domain: &str, host_only: bool) -> bool {
    if request_host.eq_ignore_ascii_case(cookie_domain) {
        return true;
    }
    if host_only {
        return false;
    }
    request_host
        .to_ascii_lowercase()
        .strip_suffix(&format!(".{}", cookie_domain.to_ascii_lowercase()))
        .is_some()
}

fn is_cookie_date_delimiter(b: u8) -> bool {
    b == b'\t'
        || (0x20..=0x2F).contains(&b)
        || (0x3B..=0x40).contains(&b)
        || (0x5B..=0x60).contains(&b)
        || (0x7B..=0x7E).contains(&b)
}

fn parse_cookie_time(token: &str) -> Option<(u32, u32, u32)> {
    let mut parts = token.split(':');
    let h_str = parts.next()?;
    let m_str = parts.next()?;
    let s_str = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let is_two_digits =
        |s: &str| (1..=2).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    if !is_two_digits(h_str) || !is_two_digits(m_str) || !is_two_digits(s_str) {
        return None;
    }
    let h: u32 = h_str.parse().ok()?;
    let m: u32 = m_str.parse().ok()?;
    let s: u32 = s_str.parse().ok()?;
    if h > 23 || m > 59 || s > 59 {
        return None;
    }
    Some((h, m, s))
}

fn parse_cookie_month(token: &str) -> Option<u32> {
    if token.len() < 3 || !token.is_ascii() {
        return None;
    }
    match token[..3].to_ascii_lowercase().as_str() {
        "jan" => Some(1),
        "feb" => Some(2),
        "mar" => Some(3),
        "apr" => Some(4),
        "may" => Some(5),
        "jun" => Some(6),
        "jul" => Some(7),
        "aug" => Some(8),
        "sep" => Some(9),
        "oct" => Some(10),
        "nov" => Some(11),
        "dec" => Some(12),
        _ => None,
    }
}

/// Parse an RFC 6265 §5.1.1 cookie `Expires` date string into UTC.
fn parse_cookie_expires(raw: &str) -> Option<DateTime<Utc>> {
    let mut time: Option<(u32, u32, u32)> = None;
    let mut day: Option<u32> = None;
    let mut month: Option<u32> = None;
    let mut year: Option<i32> = None;

    for token in raw
        .split(|c: char| c.is_ascii() && is_cookie_date_delimiter(c as u8))
        .filter(|t| !t.is_empty())
    {
        if time.is_none()
            && let Some(parsed) = parse_cookie_time(token)
        {
            time = Some(parsed);
            continue;
        }
        if day.is_none()
            && (1..=2).contains(&token.len())
            && token.bytes().all(|b| b.is_ascii_digit())
        {
            let d: u32 = token.parse().ok()?;
            if (1..=31).contains(&d) {
                day = Some(d);
                continue;
            }
        }
        if month.is_none()
            && let Some(m) = parse_cookie_month(token)
        {
            month = Some(m);
            continue;
        }
        if year.is_none()
            && (token.len() == 2 || token.len() == 4)
            && token.bytes().all(|b| b.is_ascii_digit())
        {
            let mut y: i32 = token.parse().ok()?;
            if token.len() == 2 {
                if (70..=99).contains(&y) {
                    y += 1900;
                } else {
                    y += 2000;
                }
            }
            if y >= 1601 {
                year = Some(y);
            }
        }
    }

    let (hour, minute, second) = time?;
    Utc.with_ymd_and_hms(year?, month?, day?, hour, minute, second)
        .single()
}

impl SessionCookieJar {
    pub fn store_from_header(&mut self, request_url: &Url, header_value: &str) {
        self.store_from_header_at(request_url, header_value, Utc::now());
    }

    pub fn store_from_header_at(
        &mut self,
        request_url: &Url,
        header_value: &str,
        now: DateTime<Utc>,
    ) {
        let Some(request_host) = request_url.host_str() else {
            return;
        };
        let request_host_lower = request_host.to_ascii_lowercase();
        let mut parts = header_value.split(';');
        let Some(pair) = parts.next() else {
            return;
        };
        let Some((raw_name, raw_value)) = pair.split_once('=') else {
            return;
        };
        let name = raw_name.trim();
        let value = raw_value.trim();
        if name.is_empty() || name.bytes().any(|b| b <= 32 || b == 127) {
            return;
        }

        let mut domain = request_host_lower.clone();
        let mut host_only = true;
        let mut path = default_cookie_path(request_url.path());
        let mut secure = false;
        let mut max_age: Option<i64> = None;
        let mut expires_attr: Option<DateTime<Utc>> = None;

        for attr in parts {
            let trimmed = attr.trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed.eq_ignore_ascii_case("secure") {
                secure = true;
                continue;
            }
            let Some((k, v)) = trimmed.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("path") && val.starts_with('/') {
                path = val.to_owned();
            } else if key.eq_ignore_ascii_case("domain") {
                let candidate = val.trim_start_matches('.').to_ascii_lowercase();
                // Restrict domain cookies strictly to exact trusted hosts or swu.edu.cn subdomains of the request host.
                let allowed_scope =
                    TRUSTED_SWU_HOSTS.contains(&candidate.as_str()) || candidate == "swu.edu.cn";
                if allowed_scope && domain_matches(&request_host_lower, &candidate, false) {
                    domain = candidate;
                    host_only = false;
                } else {
                    return;
                }
            } else if key.eq_ignore_ascii_case("max-age") {
                if let Ok(secs) = val.parse::<i64>() {
                    max_age = Some(secs);
                }
            } else if key.eq_ignore_ascii_case("expires")
                && let Some(parsed) = parse_cookie_expires(val)
            {
                expires_attr = Some(parsed);
            }
        }

        // RFC 6265 §5.3: Max-Age takes precedence over Expires.
        let effective_expiry = match max_age {
            Some(secs) => {
                let clamped = secs.clamp(-315_360_000_000, 315_360_000_000);
                Some(now + ChronoDuration::seconds(clamped))
            }
            None => expires_attr,
        };
        let expired = effective_expiry.is_some_and(|exp| exp <= now);

        self.cookies.retain(|c| {
            !(c.name == name && c.domain.eq_ignore_ascii_case(&domain) && c.path == path)
        });
        if !expired {
            self.cookies.push(StoredCookie {
                name: name.to_owned(),
                value: value.to_owned(),
                domain,
                host_only,
                path,
                secure,
                expires_at: effective_expiry,
            });
        }
    }

    pub fn cookie_header(&self, url: &Url) -> Option<String> {
        self.cookie_header_at(url, Utc::now())
    }

    pub fn cookie_header_at(&self, url: &Url, now: DateTime<Utc>) -> Option<String> {
        let host = url.host_str()?;
        let is_https = url.scheme() == "https";
        let req_path = url.path();
        let mut matched: Vec<&StoredCookie> = self
            .cookies
            .iter()
            .filter(|c| {
                (!c.secure || is_https)
                    && c.expires_at.is_none_or(|exp| exp > now)
                    && domain_matches(host, &c.domain, c.host_only)
                    && path_matches(req_path, &c.path)
            })
            .collect();
        // RFC 6265 §5.4: more specific cookie paths come first, preserving creation order for ties.
        matched.sort_by_key(|a| std::cmp::Reverse(a.path.len()));
        let pairs: Vec<String> = matched
            .into_iter()
            .map(|c| format!("{}={}", c.name, c.value))
            .collect();
        (!pairs.is_empty()).then(|| pairs.join("; "))
    }
}

fn is_valid_http_token(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?={}".contains(&b))
}

fn is_valid_cookie_value(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_graphic() && b != b';')
}

/// Parse and allowlist SWU office CAS cookies (`TGC`, `CASTGC`, `SESSION`, `JSESSIONID`)
/// from a transient `Cookie` header string.
pub fn parse_office_cas_cookies(raw: &str) -> Result<Vec<(String, String)>, AuthError> {
    if raw.is_empty()
        || raw.len() > 4096
        || !raw.is_ascii()
        || raw.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return Err(AuthError::from(AuthFailureReason::TokenExchangeFailed));
    }
    let trimmed = raw.trim();
    let body = if trimmed
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("cookie:"))
    {
        trimmed[7..].trim()
    } else {
        trimmed
    };
    if body.is_empty() {
        return Err(AuthError::from(AuthFailureReason::TokenExchangeFailed));
    }
    let mut pairs: Vec<(String, String)> = Vec::new();
    for segment in body.split(';') {
        let seg = segment.trim();
        if seg.is_empty() {
            continue;
        }
        let Some((raw_name, raw_value)) = seg.split_once('=') else {
            return Err(AuthError::from(AuthFailureReason::TokenExchangeFailed));
        };
        let name = raw_name.trim();
        let value = raw_value.trim();
        if !is_valid_http_token(name) || !is_valid_cookie_value(value) {
            return Err(AuthError::from(AuthFailureReason::TokenExchangeFailed));
        }
        if matches!(name, "TGC" | "CASTGC" | "SESSION" | "JSESSIONID") {
            if let Some(existing) = pairs.iter_mut().find(|(k, _)| k == name) {
                existing.1 = value.to_owned();
            } else {
                pairs.push((name.to_owned(), value.to_owned()));
            }
        }
    }
    if pairs.is_empty() {
        return Err(AuthError::from(AuthFailureReason::TokenExchangeFailed));
    }
    Ok(pairs)
}

#[derive(Clone)]
pub struct AuthHttpRequest {
    pub method: &'static str,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub form: Option<BTreeMap<String, String>>,
    pub max_bytes: usize,
}

impl fmt::Debug for AuthHttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthHttpRequest")
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}

#[derive(Clone)]
pub struct AuthHttpResponse {
    pub url: String,
    pub status: u16,
    pub location: Option<String>,
    pub body: Vec<u8>,
}

impl fmt::Debug for AuthHttpResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthHttpResponse")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AuthSessionError {
    Network,
    ResponseTooLarge,
}

impl fmt::Display for AuthSessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network => f.write_str("认证网络请求失败"),
            Self::ResponseTooLarge => f.write_str("认证响应体积超出限制"),
        }
    }
}

impl std::error::Error for AuthSessionError {}

pub trait AuthHttpSession {
    fn execute(&mut self, request: AuthHttpRequest) -> Result<AuthHttpResponse, AuthSessionError>;

    fn seed_office_cas_cookies(&mut self, _pairs: &[(String, String)]) {}
}

pub struct ReqwestAuthSession {
    client: Client,
    cookies: SessionCookieJar,
}

fn configure_auth_client_builder(builder: ClientBuilder, timeout: Duration) -> ClientBuilder {
    builder
        .user_agent(AUTH_USER_AGENT)
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
}

impl ReqwestAuthSession {
    pub fn new(timeout: Duration) -> Result<Self, AuthError> {
        if timeout.is_zero() {
            return Err(AuthError::from(AuthFailureReason::NetworkError));
        }
        let client = configure_auth_client_builder(Client::builder().https_only(true), timeout)
            .build()
            .map_err(|_| AuthError::from(AuthFailureReason::NetworkError))?;
        Ok(Self {
            client,
            cookies: SessionCookieJar::default(),
        })
    }
}

impl AuthHttpSession for ReqwestAuthSession {
    fn execute(&mut self, request: AuthHttpRequest) -> Result<AuthHttpResponse, AuthSessionError> {
        let parsed_url = Url::parse(&request.url).map_err(|_| AuthSessionError::Network)?;
        let mut builder = match request.method {
            "GET" => self.client.get(parsed_url.clone()),
            "POST" => self.client.post(parsed_url.clone()),
            _ => return Err(AuthSessionError::Network),
        };
        for (name, value) in &request.headers {
            if name.eq_ignore_ascii_case("host") || name.eq_ignore_ascii_case("cookie") {
                continue;
            }
            let header_name =
                HeaderName::from_bytes(name.as_bytes()).map_err(|_| AuthSessionError::Network)?;
            if header_name == HOST || header_name == COOKIE {
                continue;
            }
            let mut header_value =
                HeaderValue::from_str(value).map_err(|_| AuthSessionError::Network)?;
            header_value.set_sensitive(true);
            builder = builder.header(header_name, header_value);
        }
        if let Some(cookie_value) = self.cookies.cookie_header(&parsed_url)
            && let Ok(mut hv) = HeaderValue::from_str(&cookie_value)
        {
            hv.set_sensitive(true);
            builder = builder.header(COOKIE, hv);
        }
        if let Some(form) = &request.form {
            builder = builder.form(form);
        }
        let response = builder.send().map_err(|_| AuthSessionError::Network)?;
        let status = response.status().as_u16();
        let response_url = response.url().as_str().to_owned();
        for header in response.headers().get_all(SET_COOKIE) {
            if let Ok(raw) = header.to_str() {
                self.cookies.store_from_header(response.url(), raw);
            }
        }
        let location = response
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        if response
            .content_length()
            .is_some_and(|n| n > request.max_bytes as u64)
        {
            return Err(AuthSessionError::ResponseTooLarge);
        }
        let mut body = Vec::new();
        response
            .take(request.max_bytes as u64 + 1)
            .read_to_end(&mut body)
            .map_err(|_| AuthSessionError::Network)?;
        if body.len() > request.max_bytes {
            return Err(AuthSessionError::ResponseTooLarge);
        }
        Ok(AuthHttpResponse {
            url: response_url,
            status,
            location,
            body,
        })
    }

    fn seed_office_cas_cookies(&mut self, pairs: &[(String, String)]) {
        let office_login_url = Url::parse("https://of.swu.edu.cn/cas/login").expect("valid URL");
        for (name, value) in pairs {
            if is_valid_http_token(name) && is_valid_cookie_value(value) {
                self.cookies.store_from_header(
                    &office_login_url,
                    &format!("{name}={value}; Path=/; Secure"),
                );
            }
        }
    }
}

pub(crate) fn map_session_err(err: AuthSessionError) -> AuthError {
    match err {
        AuthSessionError::Network => AuthError::from(AuthFailureReason::NetworkError),
        AuthSessionError::ResponseTooLarge => AuthError::from(AuthFailureReason::OAuthFlowChanged),
    }
}

pub(crate) fn session_get(
    session: &mut dyn AuthHttpSession,
    url: &str,
    max_bytes: usize,
) -> Result<AuthHttpResponse, AuthError> {
    session_get_with_headers(session, url, BTreeMap::new(), max_bytes)
}

pub(crate) fn session_get_with_headers(
    session: &mut dyn AuthHttpSession,
    url: &str,
    headers: BTreeMap<String, String>,
    max_bytes: usize,
) -> Result<AuthHttpResponse, AuthError> {
    session
        .execute(AuthHttpRequest {
            method: "GET",
            url: url.to_owned(),
            headers,
            form: None,
            max_bytes,
        })
        .map_err(map_session_err)
}

fn session_post(
    session: &mut dyn AuthHttpSession,
    url: &str,
    form: BTreeMap<String, String>,
) -> Result<AuthHttpResponse, AuthError> {
    session_post_with_headers(session, url, BTreeMap::new(), form)
}

pub(crate) fn session_post_with_headers(
    session: &mut dyn AuthHttpSession,
    url: &str,
    headers: BTreeMap<String, String>,
    form: BTreeMap<String, String>,
) -> Result<AuthHttpResponse, AuthError> {
    session
        .execute(AuthHttpRequest {
            method: "POST",
            url: url.to_owned(),
            headers,
            form: Some(form),
            max_bytes: MAX_AUTH_RESPONSE_BYTES,
        })
        .map_err(map_session_err)
}

pub(crate) fn ensure_http_ok(status: u16) -> Result<(), AuthError> {
    if (200..=299).contains(&status) {
        Ok(())
    } else {
        Err(AuthError::from(AuthFailureReason::NetworkError))
    }
}

fn discover_login_flow(session: &mut dyn AuthHttpSession) -> Result<OAuthFlow, AuthError> {
    validate_trusted_swu_url(
        CAS_LOGIN_ENTRY_URL,
        Some("of.swu.edu.cn"),
        Some("/cas/oauth/login/SWU_CAS2_FEDERAL"),
    )
    .map_err(|e| AuthError::from(e.reason))?;

    let resp = session_get(session, CAS_LOGIN_ENTRY_URL, MAX_AUTH_RESPONSE_BYTES)?;
    if !(300..400).contains(&resp.status) {
        ensure_http_ok(resp.status)?;
    }
    let authorize_url = resolve_trusted_redirect(
        &resp.url,
        resp.status,
        resp.location.as_deref(),
        Some("uaaap.swu.edu.cn"),
        Some("/cas/oauth2.0/authorize"),
    )
    .map_err(|e| AuthError::from(e.reason))?;
    let (state, cas_callback_url) =
        validate_oauth_authorize_url(&authorize_url).map_err(|e| AuthError::from(e.reason))?;

    let resp = session_get(session, &authorize_url, MAX_AUTH_RESPONSE_BYTES)?;
    if !(300..400).contains(&resp.status) {
        ensure_http_ok(resp.status)?;
    }
    let cas_login_url = resolve_trusted_redirect(
        &resp.url,
        resp.status,
        resp.location.as_deref(),
        Some("uaaap.swu.edu.cn"),
        Some("/cas/login"),
    )
    .map_err(|e| AuthError::from(e.reason))?;
    validate_cas_login_url(&cas_login_url, &authorize_url)
        .map_err(|e| AuthError::from(e.reason))?;

    let resp = session_get(session, &cas_login_url, MAX_AUTH_RESPONSE_BYTES)?;
    if resp.status != 200 {
        ensure_http_ok(resp.status)?;
        return Err(AuthError::from(AuthFailureReason::OAuthFlowChanged));
    }
    let cas_html = String::from_utf8_lossy(&resp.body);
    let federated_cas_login_url = discover_federated_cas_login_url(&cas_login_url, &cas_html)
        .map_err(|e| AuthError::from(e.reason))?;

    let idm_authorize_url = build_idm_authorize_url(&federated_cas_login_url);
    validate_trusted_swu_url(
        &idm_authorize_url,
        Some("idm.swu.edu.cn"),
        Some("/am/oauth2/authorize"),
    )
    .map_err(|e| AuthError::from(e.reason))?;
    let resp = session_get(session, &idm_authorize_url, MAX_AUTH_RESPONSE_BYTES)?;
    if !(300..400).contains(&resp.status) {
        ensure_http_ok(resp.status)?;
    }
    let mut login_url =
        resolve_legacy_idm_login_redirect(&resp.url, resp.status, resp.location.as_deref())
            .map_err(|e| AuthError::from(e.reason))?;
    validate_idm_login_url(&login_url, &idm_authorize_url)
        .map_err(|e| AuthError::from(e.reason))?;

    for _ in 0..3 {
        let resp = session_get(session, &login_url, MAX_AUTH_RESPONSE_BYTES)?;
        if !matches!(resp.status, 301 | 302 | 303 | 307 | 308) {
            ensure_http_ok(resp.status)?;
            let login_html = String::from_utf8_lossy(&resp.body);
            return parse_login_form(
                &login_html,
                &resp.url,
                &state,
                &cas_callback_url,
                &idm_authorize_url,
            )
            .map_err(|e| AuthError::from(e.reason));
        }
        login_url =
            resolve_legacy_idm_login_redirect(&resp.url, resp.status, resp.location.as_deref())
                .map_err(|e| AuthError::from(e.reason))?;
        validate_idm_login_url(&login_url, &idm_authorize_url)
            .map_err(|e| AuthError::from(e.reason))?;
    }
    Err(AuthError::from(AuthFailureReason::OAuthFlowChanged))
}

struct FollowedAuthResponse {
    response: AuthHttpResponse,
    cas_callback_completed: bool,
}

fn follow_trusted_auth_redirects(
    session: &mut dyn AuthHttpSession,
    mut response: AuthHttpResponse,
    max_redirects: usize,
    expected_oauth_state: Option<&str>,
) -> Result<FollowedAuthResponse, AuthError> {
    let mut cas_callback_completed = false;
    for _ in 0..max_redirects {
        if !matches!(response.status, 301 | 302 | 303 | 307 | 308) {
            return Ok(FollowedAuthResponse {
                response,
                cas_callback_completed,
            });
        }
        match resolve_auth_chain_hop(&response.url, response.status, response.location.as_deref())
            .map_err(|e| AuthError::from(e.reason))?
        {
            AuthRedirectTarget::FragmentTicket {
                request_url,
                raw_url,
            } => {
                response = session_get(session, &request_url, MAX_AUTH_RESPONSE_BYTES)?;
                if !matches!(response.status, 301 | 302 | 303 | 307 | 308) {
                    response.url = raw_url;
                }
            }
            AuthRedirectTarget::Url(target) => {
                if let Some(expected_state) = expected_oauth_state
                    && validate_cas_oauth_callback_hop(&target, expected_state)
                        .map_err(|e| AuthError::from(e.reason))?
                {
                    cas_callback_completed = true;
                }
                response = session_get(session, &target, MAX_AUTH_RESPONSE_BYTES)?;
            }
        }
    }
    Err(AuthError::from(AuthFailureReason::OAuthFlowChanged))
}

fn fetch_captcha(
    session: &mut dyn AuthHttpSession,
    captcha_url: &str,
) -> Result<Vec<u8>, AuthError> {
    let resp = session
        .execute(AuthHttpRequest {
            method: "GET",
            url: captcha_url.to_owned(),
            headers: BTreeMap::new(),
            form: None,
            max_bytes: MAX_CAPTCHA_BYTES,
        })
        .map_err(|err| match err {
            AuthSessionError::Network => AuthError::from(AuthFailureReason::NetworkError),
            AuthSessionError::ResponseTooLarge => AuthError::from(
                OAuthDiscoveryError::flow(OAuthDiscoveryDetail::CaptchaUnavailable).reason,
            ),
        })?;
    if (300..400).contains(&resp.status) {
        return Err(AuthError::from(AuthFailureReason::OAuthFlowChanged));
    }
    if matches!(resp.status, 408 | 412 | 425 | 429 | 500..=599) {
        return Err(AuthError::from(AuthFailureReason::NetworkError));
    }
    if resp.status != 200 {
        return Err(AuthError::from(AuthFailureReason::OAuthFlowChanged));
    }
    if resp.body.len() > MAX_CAPTCHA_BYTES {
        return Err(AuthError::from(AuthFailureReason::OAuthFlowChanged));
    }
    Ok(resp.body)
}

fn solve_captcha(
    session: &mut dyn AuthHttpSession,
    captcha_url: &str,
    captcha: &dyn CaptchaProvider,
    sleep: &mut impl FnMut(Duration),
) -> Result<String, AuthError> {
    let max_attempts = if captcha.retry_on_implausible() { 3 } else { 1 };
    for attempt in 1..=max_attempts {
        match fetch_captcha(session, captcha_url) {
            Ok(image) => {
                if image.is_empty() {
                    if !captcha.retry_on_implausible() || attempt >= max_attempts {
                        return Err(AuthError::from(AuthFailureReason::CaptchaFailed));
                    }
                } else {
                    match captcha.solve(&image) {
                        Ok(Some(answer)) if is_plausible_captcha(&answer) => return Ok(answer),
                        Ok(_) | Err(_) => {
                            if !captcha.retry_on_implausible() || attempt >= max_attempts {
                                return Err(AuthError::from(AuthFailureReason::CaptchaFailed));
                            }
                        }
                    }
                }
            }
            Err(err) if err.reason == AuthFailureReason::NetworkError => {
                if !captcha.retry_on_implausible() || attempt >= max_attempts {
                    return Err(err);
                }
            }
            Err(err) => return Err(err),
        }
        if attempt < max_attempts {
            sleep(Duration::from_millis(500));
        }
    }
    Err(AuthError::from(AuthFailureReason::CaptchaFailed))
}

fn submit_identity_selection_if_needed(
    session: &mut dyn AuthHttpSession,
    response: AuthHttpResponse,
    login_url: &str,
    goto_value: &str,
) -> Result<AuthHttpResponse, AuthError> {
    if extract_ticket_from_url(&response.url).is_some() {
        return Ok(response);
    }
    let html = String::from_utf8_lossy(&response.body);
    let Some(identity_code) = choose_identity_code(&html) else {
        return Ok(response);
    };
    let parsed_login =
        validate_trusted_swu_url(login_url, Some("idm.swu.edu.cn"), Some("/am/UI/Login"))
            .map_err(|e| AuthError::from(e.reason))?;
    if parsed_login.query().is_some() {
        return Err(AuthError::from(AuthFailureReason::OAuthFlowChanged));
    }
    let form = identity_selection_data(&html, &identity_code, goto_value)
        .map_err(|e| AuthError::from(e.reason))?;
    session_post(session, login_url, form)
}

/// Authenticate using an injectable HTTP session (used by production and offline tests).
pub fn authenticate_token_with_session(
    session: &mut dyn AuthHttpSession,
    username: &str,
    password: &str,
    captcha: &dyn CaptchaProvider,
    max_login_attempts: usize,
    mut sleep: impl FnMut(Duration),
) -> Result<String, AuthError> {
    if max_login_attempts < 1 {
        return Err(AuthError::from(AuthFailureReason::CaptchaFailed));
    }

    // Step 1: Discover OAuth state, callback, and login form from trusted HTTPS responses.
    let flow = discover_login_flow(session)?;
    debug_auth_log("已从可信响应发现登录流程");

    // Step 2: Encrypt credentials with SWU legacy DES.
    let (encrypted_username, encrypted_password) =
        des_encrypt_pair(username, password, &flow.code_random);

    // Steps 3-4: Fetch captcha and submit login form; retry only on explicit server captcha reject.
    let mut final_login_response: Option<FollowedAuthResponse> = None;
    for attempt in 1..=max_login_attempts {
        let code = solve_captcha(session, &flow.captcha_url, captcha, &mut sleep)?;
        debug_auth_log("验证码已识别");
        let form_data =
            build_login_form_data(&flow, &encrypted_username, &encrypted_password, &code);
        let resp = session_post(session, &flow.form_action, form_data)?;
        let followed =
            follow_trusted_auth_redirects(session, resp, MAX_AUTH_REDIRECTS, Some(&flow.state))?;
        debug_auth_log(&format!(
            "登录提交响应: {}",
            describe_auth_response(followed.response.status, &followed.response.url)
        ));
        if followed.cas_callback_completed {
            validate_cas_callback_response(followed.response.status, &followed.response.url)
                .map_err(|_| AuthError::from(AuthFailureReason::NetworkError))?;
            final_login_response = Some(followed);
            break;
        }
        validate_idm_login_response(followed.response.status, &followed.response.url)
            .map_err(|_| AuthError::from(AuthFailureReason::NetworkError))?;
        let body_text = String::from_utf8_lossy(&followed.response.body);
        match validate_login_result_text(&body_text) {
            Ok(()) => {
                final_login_response = Some(followed);
                break;
            }
            Err(err)
                if err.reason == AuthFailureReason::CaptchaFailed
                    && attempt < max_login_attempts =>
            {
                sleep(Duration::from_secs(1));
                continue;
            }
            Err(err) => return Err(err),
        }
    }

    let mut followed =
        final_login_response.ok_or_else(|| AuthError::from(AuthFailureReason::CaptchaFailed))?;

    // Step 5: Handle optional multi-identity selection page when CAS callback has not yet completed.
    if !followed.cas_callback_completed {
        let response = submit_identity_selection_if_needed(
            session,
            followed.response,
            &flow.form_action,
            flow.goto_value(),
        )?;
        followed = follow_trusted_auth_redirects(
            session,
            response,
            MAX_AUTH_REDIRECTS,
            Some(&flow.state),
        )?;
        debug_auth_log(&format!(
            "身份选择响应: {}",
            describe_auth_response(followed.response.status, &followed.response.url)
        ));
        if followed.cas_callback_completed {
            validate_cas_callback_response(followed.response.status, &followed.response.url)
                .map_err(|_| AuthError::from(AuthFailureReason::NetworkError))?;
        } else {
            validate_idm_login_response(followed.response.status, &followed.response.url)
                .map_err(|_| AuthError::from(AuthFailureReason::NetworkError))?;
        }
    }

    // Steps 6-7b: Obtain final of.swu.edu.cn token ticket, either directly from the completed
    // server redirect chain (2026-12-10+) or via legacy 412 ticket transform + manual callback.
    let token_st = if followed.cas_callback_completed {
        debug_auth_log("已在重定向链中完成 CAS callback，直接换取令牌");
        extract_office_ticket_from_url(&followed.response.url)
            .ok_or_else(|| AuthError::from(AuthFailureReason::TicketFailed))?
    } else {
        // Step 6: Extract and transform CAS ticket.
        let ticket_st = extract_cas_authorize_ticket_from_url(&followed.response.url)
            .ok_or_else(|| AuthError::from(AuthFailureReason::TicketFailed))?;
        let ticket_cd = transform_ticket(&ticket_st);

        // Step 7a: Visit discovered CAS callback URL.
        let callback_url =
            build_cas_callback_url(&flow, &ticket_cd).map_err(|e| AuthError::from(e.reason))?;
        let response = session_get(session, &callback_url, MAX_AUTH_RESPONSE_BYTES)?;
        let callback_followed = follow_trusted_auth_redirects(
            session,
            response,
            MAX_AUTH_REDIRECTS,
            Some(&flow.state),
        )?;
        debug_auth_log(&format!(
            "CAS callback 响应: {}",
            describe_auth_response(
                callback_followed.response.status,
                &callback_followed.response.url,
            )
        ));
        validate_cas_callback_response(
            callback_followed.response.status,
            &callback_followed.response.url,
        )
        .map_err(|_| AuthError::from(AuthFailureReason::NetworkError))?;

        // Step 7b: Extract final token ticket.
        extract_office_ticket_from_url(&callback_followed.response.url)
            .ok_or_else(|| AuthError::from(AuthFailureReason::TicketFailed))?
    };

    // Step 7c: Exchange ticket for fighter-auth-token.
    exchange_st_for_token(session, &token_st)
}

pub(crate) fn exchange_st_for_token(
    session: &mut dyn AuthHttpSession,
    ticket_st: &str,
) -> Result<String, AuthError> {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("token", ticket_st)
        .append_pair("remember", "true")
        .finish();
    let exchange_url = format!("{TOKEN_EXCHANGE_URL}?{query}");
    let response = session_get(session, &exchange_url, MAX_AUTH_RESPONSE_BYTES)?;
    if (300..400).contains(&response.status) {
        return Err(AuthError::from(AuthFailureReason::TokenExchangeFailed));
    }
    ensure_http_ok(response.status)?;
    let payload: Value = serde_json::from_slice(&response.body)
        .map_err(|_| AuthError::from(AuthFailureReason::TokenExchangeFailed))?;
    let token = payload
        .as_object()
        .and_then(|obj| obj.get("data"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AuthError::from(AuthFailureReason::TokenExchangeFailed))?;
    debug_auth_log("登录成功，认证结果已确认");
    Ok(token.to_owned())
}

/// Execute the full SWU unified-identity HTTPS authentication flow and return a bearer token.
pub fn authenticate_token(
    username: &str,
    password: &str,
    timeout: Duration,
    captcha: &dyn CaptchaProvider,
) -> Result<String, AuthError> {
    let mut session = ReqwestAuthSession::new(timeout)?;
    authenticate_token_with_session(&mut session, username, password, captcha, 3, |delay| {
        std::thread::sleep(delay);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expires_in_past_deletes_existing_cookie_like_openam_logout() {
        let login_url = Url::parse("https://idm.swu.edu.cn/am/UI/Login").unwrap();
        let auth_url = Url::parse("https://idm.swu.edu.cn/am/oauth2/authorize").unwrap();
        let now = Utc.with_ymd_and_hms(2026, 12, 4, 15, 20, 0).unwrap();

        let mut jar = SessionCookieJar::default();
        jar.store_from_header_at(&login_url, "AMAuthCookie=active; Path=/", now);
        jar.store_from_header_at(&login_url, "SESSION=sid-1; Path=/am; HttpOnly", now);
        jar.store_from_header_at(&login_url, "iPlanetDirectoryPro=sso-1; Path=/", now);
        jar.store_from_header_at(
            &login_url,
            "AMAuthCookie=LOGOUT; Expires=Thu, 01-Jan-1970 00:00:10 GMT; Path=/",
            now,
        );

        assert_eq!(
            jar.cookie_header_at(&auth_url, now).as_deref(),
            Some("SESSION=sid-1; iPlanetDirectoryPro=sso-1")
        );
    }

    #[test]
    fn expires_in_future_keeps_cookie() {
        let cas_url = Url::parse("https://uaaap.swu.edu.cn/cas/oauth2.0/authorize").unwrap();
        let now = Utc.with_ymd_and_hms(2026, 12, 4, 15, 20, 0).unwrap();

        let mut jar = SessionCookieJar::default();
        jar.store_from_header_at(
            &cas_url,
            "61zqTsrO93nzO=edge-1; Path=/; expires=Mon, 01 Dec 2036 15:20:29 GMT; Secure; HttpOnly",
            now,
        );

        assert_eq!(
            jar.cookie_header_at(&cas_url, now).as_deref(),
            Some("61zqTsrO93nzO=edge-1")
        );
        let after_expiry = Utc.with_ymd_and_hms(2036, 12, 1, 15, 20, 29).unwrap();
        assert_eq!(jar.cookie_header_at(&cas_url, after_expiry), None);
    }

    #[test]
    fn max_age_takes_precedence_over_expires() {
        let cas_url = Url::parse("https://uaaap.swu.edu.cn/cas/login").unwrap();
        let now = Utc.with_ymd_and_hms(2026, 12, 4, 15, 20, 0).unwrap();

        let mut jar = SessionCookieJar::default();
        jar.store_from_header_at(
            &cas_url,
            "KEEP=yes; Max-Age=60; Expires=Thu, 01-Jan-1970 00:00:10 GMT; Path=/cas/",
            now,
        );
        jar.store_from_header_at(
            &cas_url,
            "DROP=no; Max-Age=0; Expires=Mon, 01 Dec 2036 15:20:29 GMT; Path=/cas/",
            now,
        );

        assert_eq!(
            jar.cookie_header_at(&cas_url, now).as_deref(),
            Some("KEEP=yes")
        );
    }

    #[test]
    fn cookie_header_orders_more_specific_paths_first() {
        let idm_root = Url::parse("https://idm.swu.edu.cn/").unwrap();
        let idm_am = Url::parse("https://idm.swu.edu.cn/am/UI/Login").unwrap();
        let now = Utc.with_ymd_and_hms(2026, 12, 4, 15, 20, 0).unwrap();

        let mut jar = SessionCookieJar::default();
        jar.store_from_header_at(&idm_root, "ROOT_A=1; Path=/", now);
        jar.store_from_header_at(&idm_am, "AM_SPEC=2; Path=/am", now);
        jar.store_from_header_at(&idm_root, "ROOT_B=3; Path=/", now);

        assert_eq!(
            jar.cookie_header_at(&idm_am, now).as_deref(),
            Some("AM_SPEC=2; ROOT_A=1; ROOT_B=3")
        );
    }

    #[test]
    fn validate_login_result_text_classifies_live_idm_dynamic_captcha_failure() {
        assert_eq!(
            validate_login_result_text("<h3>验证失败。动态口令验证失败。</h3>"),
            Err(AuthError::from(AuthFailureReason::CaptchaFailed))
        );
    }

    #[test]
    fn des_matches_all_printable_ascii_and_24_char_random() {
        let random = "Ab+Cd/Ef01=GhIjKlMnOpQr=";
        let cases = [
            (
                " !\"#$%&'()*+,-.",
                "/0123456789:;<=",
                "6C63EE4289573D90B105B4D40234C7737156853B6DE2EA9C95B0D6BFEA29C10E",
                "7F96B67F5AE1724B0D77A1A26AAA4A2F3BBE40EB991820AD9768E508635ED180",
            ),
            (
                ">?@ABCDEFGHIJKL",
                "MNOPQRSTUVWXYZ[",
                "EB3A61B6D13E3FD2CC8EE4B0887AF9AB08563C7462F5A79D5F4E788ECBE5C07B",
                "2C23B5456A0ED4E2AFC84517ED3F1CF2DDD34AEFA58419026C5A3D2BDBA7791C",
            ),
            (
                "\\]^_`abcdefghij",
                "klmnopqrstuvwxy",
                "9A7CFDD9C6BE1765CC244CDB02641000B60FEBD1F8E1554ACF0144DD66CEBCCB",
                "4D8538363D9B14A5FBFA32D1BDAE88B5F5B99D1FE6552C0186B8F4184BECE719",
            ),
            (
                "z{|}~",
                " !\"#$%&'()*+,-.",
                "DCAA9BCC7FC93F228A995B58451004C8",
                "6C63EE4289573D90B105B4D40234C7737156853B6DE2EA9C95B0D6BFEA29C10E",
            ),
        ];
        for (u, p, expected_u, expected_p) in cases {
            let (actual_u, actual_p) = des_encrypt_pair(u, p, random);
            assert_eq!(actual_u, expected_u, "u mismatch for {u:?}");
            assert_eq!(actual_p, expected_p, "p mismatch for {p:?}");
        }
    }

    #[test]
    fn reqwest_post_form_wire_matches_python_urlencode() {
        use std::io::Write;
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
                if let Some(hdr_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers_text = String::from_utf8_lossy(&raw[..hdr_end]);
                    let content_len = headers_text
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.trim()
                                .eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    if raw.len() >= hdr_end + 4 + content_len {
                        break;
                    }
                }
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .unwrap();
            raw
        });

        let mut form = BTreeMap::new();
        form.insert("IDToken1".to_owned(), "A".repeat(64));
        form.insert("IDToken2".to_owned(), "B".repeat(64));
        form.insert("IDToken3".to_owned(), String::new());
        form.insert(
            "SunQueryParamsString".to_owned(),
            "c2VydmljZT1pbml0U2VydmljZQ==".to_owned(),
        );
        form.insert("encoded".to_owned(), "true".to_owned());
        form.insert("goto".to_owned(), "aHR0cDovL2lkbS9hPTErMi8zPQ==".to_owned());
        form.insert("gotoOnFail".to_owned(), String::new());
        form.insert("gx_charset".to_owned(), "UTF-8".to_owned());
        form.insert("validateCode".to_owned(), "1234".to_owned());

        let client =
            configure_auth_client_builder(Client::builder().no_proxy(), Duration::from_secs(5))
                .build()
                .unwrap();
        let resp = client
            .post(format!("http://{addr}/am/UI/Login"))
            .header(
                COOKIE,
                HeaderValue::from_static(
                    "SESSION=abc; 61zqTsrO93nzO=xyz; amlbcookie=01; AMAuthCookie=tok",
                ),
            )
            .form(&form)
            .send()
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);

        let raw = handle.join().unwrap();
        let raw_text = String::from_utf8(raw).unwrap();
        let (head, body) = raw_text.split_once("\r\n\r\n").unwrap();
        let lower_head = head.to_ascii_lowercase();
        assert!(!lower_head.contains("transfer-encoding:"));
        assert!(!lower_head.contains("expect:"));
        assert!(lower_head.contains(&format!(
            "user-agent: {}",
            AUTH_USER_AGENT.to_ascii_lowercase()
        )));
        assert!(lower_head.contains("content-type: application/x-www-form-urlencoded"));
        assert_eq!(
            body,
            "IDToken1=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&IDToken2=BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB&IDToken3=&SunQueryParamsString=c2VydmljZT1pbml0U2VydmljZQ%3D%3D&encoded=true&goto=aHR0cDovL2lkbS9hPTErMi8zPQ%3D%3D&gotoOnFail=&gx_charset=UTF-8&validateCode=1234"
        );
    }

    #[test]
    fn reqwest_session_seeds_host_only_office_cookies_and_filters_unsafe_headers() {
        use std::io::Write;
        use std::net::TcpListener;

        let mut session = ReqwestAuthSession {
            client: configure_auth_client_builder(
                Client::builder().no_proxy(),
                Duration::from_secs(5),
            )
            .build()
            .unwrap(),
            cookies: SessionCookieJar::default(),
        };
        session.seed_office_cas_cookies(&[
            ("TGC".to_owned(), "tgt-secret".to_owned()),
            ("SESSION".to_owned(), "sess-secret".to_owned()),
            ("BAD".to_owned(), "evil; Domain=swu.edu.cn".to_owned()),
        ]);

        let office_https = Url::parse("https://of.swu.edu.cn/cas/login").unwrap();
        let office_http = Url::parse("http://of.swu.edu.cn/cas/login").unwrap();
        let uaaap_https = Url::parse("https://uaaap.swu.edu.cn/cas/login").unwrap();
        let idm_https = Url::parse("https://idm.swu.edu.cn/am/UI/Login").unwrap();

        assert_eq!(
            session.cookies.cookie_header(&office_https).as_deref(),
            Some("TGC=tgt-secret; SESSION=sess-secret")
        );
        assert_eq!(session.cookies.cookie_header(&office_http), None);
        assert_eq!(session.cookies.cookie_header(&uaaap_https), None);
        assert_eq!(session.cookies.cookie_header(&idm_https), None);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
                if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .unwrap();
            raw
        });

        let mut headers = BTreeMap::new();
        headers.insert("Host".to_owned(), "evil.invalid".to_owned());
        headers.insert("Cookie".to_owned(), "INJECTED=evil".to_owned());
        headers.insert("cookie".to_owned(), "injected2=evil".to_owned());
        headers.insert(
            "Referer".to_owned(),
            "https://login.dingtalk.com/login/qrcode.htm".to_owned(),
        );
        headers.insert("X-Requested-With".to_owned(), "XMLHttpRequest".to_owned());

        let req = AuthHttpRequest {
            method: "GET",
            url: format!("http://{addr}/test"),
            headers,
            form: None,
            max_bytes: 1024,
        };
        assert!(!format!("{req:?}").contains("evil"));
        assert!(!format!("{req:?}").contains("qrcode.htm"));

        let resp = session.execute(req).unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, b"ok");

        let raw_text = String::from_utf8(handle.join().unwrap()).unwrap();
        let lower_head = raw_text
            .split_once("\r\n\r\n")
            .unwrap()
            .0
            .to_ascii_lowercase();
        assert!(!lower_head.contains("host: evil.invalid"));
        assert!(!lower_head.contains("injected=evil"));
        assert!(!lower_head.contains("injected2=evil"));
        assert!(lower_head.contains("referer: https://login.dingtalk.com/login/qrcode.htm"));
        assert!(lower_head.contains("x-requested-with: xmlhttprequest"));
    }
}
