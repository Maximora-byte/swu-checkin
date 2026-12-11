//! Discover and validate SWU's CAS/OAuth login flow without guessed redirects.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::LazyLock;

use base64::{Engine, engine::general_purpose::STANDARD};
use regex::Regex;
use url::Url;

use crate::auth::AuthFailureReason;
use crate::html_dom::HtmlDocument;

pub const TRUSTED_SWU_HOSTS: [&str; 3] = ["of.swu.edu.cn", "uaaap.swu.edu.cn", "idm.swu.edu.cn"];

pub const CAS_LOGIN_URL: &str = "https://of.swu.edu.cn/cas/oauth/login/SWU_CAS2_FEDERAL";
pub const CAS_SERVICE_URL: &str = "https://of.swu.edu.cn/gateway/fighter-middle/api/integrate/uaap/cas/resolve-cas-return?next=https://of.swu.edu.cn/";
pub const CAS_LOGIN_ENTRY_URL: &str = "https://of.swu.edu.cn/cas/oauth/login/SWU_CAS2_FEDERAL?service=https%3A%2F%2Fof.swu.edu.cn%2Fgateway%2Ffighter-middle%2Fapi%2Fintegrate%2Fuaap%2Fcas%2Fresolve-cas-return%3Fnext%3Dhttps%3A%2F%2Fof.swu.edu.cn%2F";

pub const IDM_AUTHORIZE_URL: &str = "https://idm.swu.edu.cn/am/oauth2/authorize";
pub const IDM_OAUTH_CLIENT_ID: &str = "7c1zokoljl9bbiho6yuo";
pub const IDM_OAUTH_SCOPE: &str = "uid cn userIdCode";

pub const DINGTALK_LOGIN_URL: &str = "https://of.swu.edu.cn/cas/oauth/login/DINGTALK";
pub const DINGTALK_CALLBACK_PATH: &str = "/cas/oauth/callback/DINGTALK";
pub const DINGTALK_OAPI_HOST: &str = "oapi.dingtalk.com";
pub const DINGTALK_LOGIN_HOST: &str = "login.dingtalk.com";
pub const DINGTALK_QRCONNECT_PATH: &str = "/connect/qrconnect";
pub const DINGTALK_SNS_AUTH_PATH: &str = "/connect/oauth2/sns_authorize";
pub const DINGTALK_QRCOMMIT_PATH: &str = "/connect/qrcommit";

const OFFICE: &str = "of.swu.edu.cn";
const CAS: &str = "uaaap.swu.edu.cn";
const IDM: &str = "idm.swu.edu.cn";
const ENTRY: &str = "/cas/oauth/login/SWU_CAS2_FEDERAL";
const CAS_CALLBACK: &str = "/cas/oauth/callback/SWU_CAS2_FEDERAL";
const TICKET_CALLBACK: &str = "/cas/oauth2.0/callbackAuthorize";
const SERVICE_RETURN: &str = "/gateway/fighter-middle/api/integrate/uaap/cas/resolve-cas-return";
const IDM_AUTH: &str = "/am/oauth2/authorize";
const IDM_LOGIN: &str = "/am/UI/Login";
const IDM_KEYS: &[&str] = &[
    "service",
    "response_type",
    "client_id",
    "scope",
    "redirect_uri",
    "decision",
];
const FORM_KEYS: &[&str] = &[
    "IDToken1",
    "IDToken2",
    "IDToken3",
    "goto",
    "gotoOnFail",
    "SunQueryParamsString",
    "encoded",
    "validateCode",
    "gx_charset",
];
static FEDERATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"window\.location\.href\s*=\s*url\s*\+\s*['"]federalEnable=true['"]\s*;"#).unwrap()
});

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OAuthInputError;

impl fmt::Display for OAuthInputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("认证流程数据不符合预期")
    }
}
impl std::error::Error for OAuthInputError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OAuthDiscoveryDetail {
    UnexpectedUrl,
    UnexpectedStatus,
    RedirectLoop,
    InvalidOAuthState,
    LoginFormInvalid,
    CaptchaUnavailable,
    CasTicketInvalid,
    IdentityFormInvalid,
    UnexpectedResponse,
}

impl OAuthDiscoveryDetail {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnexpectedUrl => "unexpected_url",
            Self::UnexpectedStatus => "unexpected_status",
            Self::RedirectLoop => "redirect_loop",
            Self::InvalidOAuthState => "invalid_oauth_state",
            Self::LoginFormInvalid => "login_form_invalid",
            Self::CaptchaUnavailable => "captcha_unavailable",
            Self::CasTicketInvalid => "cas_ticket_invalid",
            Self::IdentityFormInvalid => "identity_form_invalid",
            Self::UnexpectedResponse => "unexpected_response",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OAuthDiscoveryError {
    pub reason: AuthFailureReason,
    pub detail: Option<OAuthDiscoveryDetail>,
}

impl OAuthDiscoveryError {
    pub const fn new(reason: AuthFailureReason, detail: Option<OAuthDiscoveryDetail>) -> Self {
        Self { reason, detail }
    }

    pub const fn flow(detail: OAuthDiscoveryDetail) -> Self {
        Self {
            reason: AuthFailureReason::OAuthFlowChanged,
            detail: Some(detail),
        }
    }

    pub const fn login_form() -> Self {
        Self {
            reason: AuthFailureReason::LoginPageChanged,
            detail: Some(OAuthDiscoveryDetail::LoginFormInvalid),
        }
    }
}

impl fmt::Display for OAuthDiscoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.detail {
            Some(detail) => write!(f, "OAuth/CAS 认证流程校验失败 ({})", detail.as_str()),
            None => f.write_str("OAuth/CAS 认证流程校验失败"),
        }
    }
}

impl std::error::Error for OAuthDiscoveryError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AuthStatusError {
    HttpStatus(u16),
}

impl fmt::Display for AuthStatusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HttpStatus(code) => write!(f, "认证响应状态异常 (HTTP {code})"),
        }
    }
}

impl std::error::Error for AuthStatusError {}

/// Server-discovered values needed to submit one IDM login attempt.
#[derive(Clone)]
pub struct OAuthFlow {
    pub login_page_url: String,
    pub form_action: String,
    pub hidden_fields: BTreeMap<String, String>,
    pub state: String,
    pub code_random: String,
    pub captcha_url: String,
    pub cas_callback_url: String,
}

impl fmt::Debug for OAuthFlow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthFlow").finish_non_exhaustive()
    }
}

impl OAuthFlow {
    pub fn goto_value(&self) -> &str {
        self.hidden_fields
            .get("goto")
            .map(String::as_str)
            .unwrap_or("")
    }
}

// Raw URLs, HTML and hidden inputs have no Debug or Display representation.
#[derive(Clone, Copy)]
pub struct DiscoveryHop<'a> {
    pub request: &'a str,
    pub response_url: &'a str,
    pub status: u16,
    pub location: Option<&'a str>,
    pub html: &'a str,
}

/// Validated parameters extracted from SWU's DingTalk QR-connect redirect.
#[derive(Clone, Eq, PartialEq)]
pub struct DingTalkQrConnectParams {
    pub appid: String,
    pub redirect_uri: String,
    pub state: String,
}

impl fmt::Debug for DingTalkQrConnectParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DingTalkQrConnectParams")
            .finish_non_exhaustive()
    }
}

/// Validated redirect outcome during an authentication redirect chain.
#[derive(Clone, Eq, PartialEq)]
pub enum AuthRedirectTarget {
    Url(String),
    FragmentTicket {
        request_url: String,
        raw_url: String,
    },
}

impl fmt::Debug for AuthRedirectTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Url(_) => f.write_str("AuthRedirectTarget::Url(..)"),
            Self::FragmentTicket { .. } => f.write_str("AuthRedirectTarget::FragmentTicket { .. }"),
        }
    }
}

type InputResult<T> = std::result::Result<T, OAuthInputError>;
type Params = BTreeMap<String, String>;

fn require(ok: bool) -> InputResult<()> {
    ok.then_some(()).ok_or(OAuthInputError)
}

fn check_raw(s: &str) -> InputResult<()> {
    require(
        !s.is_empty() && s.trim() == s && !s.contains('\\') && !s.chars().any(char::is_control),
    )?;
    for (i, _) in s.match_indices('%') {
        require(
            s.as_bytes()
                .get(i + 1..i + 3)
                .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit)),
        )?;
    }
    Ok(())
}

fn parse_strict_https_url(raw: &str, allowed_hosts: &[&str]) -> InputResult<Url> {
    check_raw(raw)?;
    let url = Url::parse(raw).map_err(|_| OAuthInputError)?;
    let (scheme, rest) = raw.split_once("://").ok_or(OAuthInputError)?;
    require(scheme == "https")?;
    let (authority, tail) = rest.split_once('/').ok_or(OAuthInputError)?;
    let host = url.host_str().ok_or(OAuthInputError)?;
    require(allowed_hosts.contains(&host))?;
    // Check the raw origin and path before trusting WHATWG normalization.
    require(
        authority.eq_ignore_ascii_case(host)
            || authority.eq_ignore_ascii_case(&format!("{host}:443")),
    )?;
    let path = tail.split(['?', '#']).next().unwrap_or("");
    require(url.path().strip_prefix('/') == Some(path))?;
    Ok(url)
}

fn trusted(raw: &str, legacy: bool) -> InputResult<Url> {
    check_raw(raw)?;
    let url = Url::parse(raw).map_err(|_| OAuthInputError)?;
    let (scheme, rest) = raw.split_once("://").ok_or(OAuthInputError)?;
    let (authority, tail) = rest.split_once('/').ok_or(OAuthInputError)?;
    let host = url.host_str().ok_or(OAuthInputError)?;
    require(matches!(host, OFFICE | CAS | IDM))?;
    let port = match scheme {
        "https" => "443",
        "http" if legacy && host == IDM && matches!(url.path(), IDM_LOGIN | IDM_AUTH) => "80",
        _ => return Err(OAuthInputError),
    };
    // Check the raw origin and path before trusting WHATWG normalization.
    require(
        authority.eq_ignore_ascii_case(host)
            || authority.eq_ignore_ascii_case(&format!("{host}:{port}")),
    )?;
    let path = tail.split(['?', '#']).next().unwrap_or("");
    require(url.path().strip_prefix('/') == Some(path))?;
    Ok(url)
}

fn endpoint(raw: &str, host: &str, path: &str, legacy: bool) -> InputResult<Url> {
    let url = trusted(raw, legacy)?;
    require(url.host_str() == Some(host) && url.path() == path && url.fragment().is_none())?;
    Ok(url)
}

pub fn validate_trusted_swu_url(
    raw: &str,
    expected_host: Option<&str>,
    expected_path: Option<&str>,
) -> Result<Url, OAuthDiscoveryError> {
    let url = trusted(raw, false)
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedUrl))?;
    if url.fragment().is_some() {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::UnexpectedUrl,
        ));
    }
    if let Some(host) = expected_host
        && url.host_str() != Some(host)
    {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::UnexpectedUrl,
        ));
    }
    if let Some(path) = expected_path
        && url.path() != path
    {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::UnexpectedUrl,
        ));
    }
    Ok(url)
}

fn parse_unique_query(raw: Option<&str>) -> InputResult<Params> {
    let raw = raw.unwrap_or("");
    let mut params = Params::new();
    if !raw.is_empty() {
        require(
            raw.split('&')
                .all(|s| s.split_once('=').is_some_and(|(k, _)| !k.is_empty())),
        )?;
        for (key, value) in url::form_urlencoded::parse(raw.as_bytes()) {
            require(!key.contains('\u{fffd}') && !value.contains('\u{fffd}'))?;
            require(
                params
                    .insert(key.into_owned(), value.into_owned())
                    .is_none(),
            )?;
        }
    }
    Ok(params)
}

fn exact_query(raw: Option<&str>, keys: &[&str]) -> InputResult<Params> {
    let params = parse_unique_query(raw)?;
    require(keys.len() == params.len() && keys.iter().all(|k| params.contains_key(*k)))?;
    Ok(params)
}

fn check_next(raw: &str) -> InputResult<()> {
    require(endpoint(raw, OFFICE, "/", false)?.query().is_none())
}

fn landing(url: &Url) -> bool {
    url.host_str() == Some(OFFICE)
        && url.query().is_none()
        && url.fragment().is_none()
        && url
            .path()
            .strip_prefix("/&ticket=")
            .is_some_and(|t| !t.is_empty() && !t.contains(['/', '&']))
}

fn percent_decode_unquote(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = (*bytes.get(i + 1)? as char).to_digit(16)?;
            let lo = (*bytes.get(i + 2)? as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn service_return_fragment_ticket(raw: &str) -> Option<String> {
    let url = trusted(raw, false).ok()?;
    if url.host_str() != Some(OFFICE) || url.path() != SERVICE_RETURN {
        return None;
    }
    let fragment = url.fragment()?;
    let outer = exact_query(url.query(), &["next"]).ok()?;
    check_next(&outer["next"]).ok()?;
    let fields = fragment.strip_prefix("/casLogin?")?;
    if fields.contains('#') {
        return None;
    }
    let q = exact_query(Some(fields), &["from", "ticket"]).ok()?;
    if q["from"] != "/appCenter" || q["ticket"].is_empty() {
        return None;
    }
    Some(q["ticket"].clone())
}

/// Extract one unambiguous ticket from a validated `of.swu.edu.cn` callback/landing URL.
pub fn extract_office_ticket_from_url(raw: &str) -> Option<String> {
    if let Some(ticket) = service_return_fragment_ticket(raw) {
        return Some(ticket);
    }
    let url = trusted(raw, false).ok()?;
    if landing(&url) {
        let encoded = url.path().strip_prefix("/&ticket=")?;
        let decoded = percent_decode_unquote(encoded)?;
        return (!decoded.is_empty()).then_some(decoded);
    }
    match (url.host_str(), url.path(), url.fragment()) {
        (Some(OFFICE), SERVICE_RETURN, None) => {
            let q = exact_query(url.query(), &["next", "ticket"]).ok()?;
            check_next(&q["next"]).ok()?;
            (!q["ticket"].is_empty()).then(|| q["ticket"].clone())
        }
        _ => None,
    }
}

/// Extract one unambiguous intermediate ticket from `uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize`.
pub fn extract_cas_authorize_ticket_from_url(raw: &str) -> Option<String> {
    let url = trusted(raw, false).ok()?;
    match (url.host_str(), url.path(), url.fragment()) {
        (Some(CAS), TICKET_CALLBACK, None) => {
            let q = exact_query(url.query(), &["ticket"]).ok()?;
            (!q["ticket"].is_empty()).then(|| q["ticket"].clone())
        }
        _ => None,
    }
}

/// Extract one unambiguous ticket from a validated callback/landing URL.
pub fn extract_ticket_from_url(raw: &str) -> Option<String> {
    extract_office_ticket_from_url(raw).or_else(|| extract_cas_authorize_ticket_from_url(raw))
}

/// Report whether a ticket occurs in a recognized URL shape without exposing its value.
pub fn validate_ticket_url(raw: &str) -> InputResult<()> {
    require(extract_ticket_from_url(raw).is_some())
}

/// Recognize only the two exceptional HTTP statuses documented for ticket callbacks.
pub fn validate_callback(status: u16, raw: &str) -> InputResult<()> {
    match status {
        412 => {
            endpoint(raw, CAS, TICKET_CALLBACK, false)?;
            validate_ticket_url(raw)
        }
        404 => require(landing(&trusted(raw, false)?)),
        _ => Err(OAuthInputError),
    }
}

/// Accept 2xx responses or SWU's strictly validated ticket-bearing 412 callback.
pub fn validate_idm_login_response(status: u16, raw_url: &str) -> Result<(), AuthStatusError> {
    if status == 412 && validate_callback(412, raw_url).is_ok() {
        return Ok(());
    }
    if (200..=299).contains(&status) {
        return Ok(());
    }
    Err(AuthStatusError::HttpStatus(status))
}

/// Accept 2xx responses or SWU's strictly validated ticket-bearing 404 landing page.
pub fn validate_cas_callback_response(status: u16, raw_url: &str) -> Result<(), AuthStatusError> {
    if status == 404
        && validate_callback(404, raw_url).is_ok()
        && extract_ticket_from_url(raw_url).is_some()
    {
        return Ok(());
    }
    if (200..=299).contains(&status) {
        return Ok(());
    }
    Err(AuthStatusError::HttpStatus(status))
}

fn is_allowed_auth_path(host: &str, path: &str) -> bool {
    match host {
        IDM => matches!(path, IDM_AUTH | IDM_LOGIN),
        CAS => matches!(
            path,
            "/cas/login" | "/cas/oauth2.0/authorize" | TICKET_CALLBACK
        ),
        OFFICE => matches!(path, "/cas/login" | CAS_CALLBACK | SERVICE_RETURN),
        _ => false,
    }
}

/// Return a non-sensitive stage label suitable for diagnostics.
pub fn describe_auth_response(status: u16, raw_url: &str) -> String {
    let Ok(parsed) = Url::parse(raw_url) else {
        return format!("status={status} host=missing path=/<unexpected-path>");
    };
    let host = parsed.host_str().unwrap_or("missing");
    let path = if parsed
        .path()
        .strip_prefix("/&ticket=")
        .is_some_and(|t| !t.is_empty() && !t.contains(['/', '&']))
    {
        "/<ticket-landing>"
    } else if is_allowed_auth_path(host, parsed.path()) {
        parsed.path()
    } else {
        "/<unexpected-path>"
    };
    format!("status={status} host={host} path={path}")
}

fn resolve_raw_location(base: &Url, location: &str) -> InputResult<String> {
    check_raw(location)?;
    if location.contains("://") && !location.starts_with('/') {
        return Ok(location.to_owned());
    }
    require(location.starts_with('/') && !location.starts_with("//"))?;
    Ok(format!(
        "{}{}",
        base.origin().ascii_serialization(),
        location
    ))
}

fn resolve(base: &Url, location: &str) -> InputResult<Url> {
    let joined = resolve_raw_location(base, location)?;
    trusted(&joined, true)
}

fn is_redirect_status(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

pub(crate) fn is_redirect_status_code(status: u16) -> bool {
    is_redirect_status(status)
}

pub(crate) fn resolve_relative_https_location(
    response_url: &str,
    location: Option<&str>,
    allowed_base_hosts: &[&str],
) -> Result<String, OAuthDiscoveryError> {
    let location = location
        .filter(|s| !s.is_empty())
        .ok_or_else(|| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedResponse))?;
    let base = parse_strict_https_url(response_url, allowed_base_hosts)
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedUrl))?;
    resolve_raw_location(&base, location)
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedUrl))
}

fn check_redirect(
    hop: &DiscoveryHop<'_>,
    target: &DiscoveryHop<'_>,
    legacy: bool,
) -> InputResult<()> {
    require(is_redirect_status(hop.status))?;
    let mut url = resolve(
        &trusted(hop.response_url, false)?,
        hop.location.ok_or(OAuthInputError)?,
    )?;
    if url.scheme() == "http" {
        require(
            legacy
                && url.host_str() == Some(IDM)
                && url.path() == IDM_LOGIN
                && url.fragment().is_none(),
        )?;
        url.set_scheme("https").map_err(|_| OAuthInputError)?;
    }
    require(url == trusted(target.request, false)?)
}

pub fn resolve_trusted_redirect(
    response_url: &str,
    status: u16,
    location: Option<&str>,
    expected_host: Option<&str>,
    expected_path: Option<&str>,
) -> Result<String, OAuthDiscoveryError> {
    if !is_redirect_status(status) {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::UnexpectedStatus,
        ));
    }
    let location = location
        .filter(|s| !s.is_empty())
        .ok_or_else(|| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedResponse))?;
    let base = trusted(response_url, false)
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedUrl))?;
    let joined = resolve_raw_location(&base, location)
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedUrl))?;
    validate_trusted_swu_url(&joined, expected_host, expected_path)?;
    Ok(joined)
}

/// Upgrade IDM's exact legacy HTTP Login Location without requesting HTTP.
pub fn resolve_legacy_idm_login_redirect(
    response_url: &str,
    status: u16,
    location: Option<&str>,
) -> Result<String, OAuthDiscoveryError> {
    if !is_redirect_status(status) {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::UnexpectedStatus,
        ));
    }
    let location = location
        .filter(|s| !s.is_empty())
        .ok_or_else(|| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedResponse))?;
    let base = trusted(response_url, false)
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedUrl))?;
    let mut url = resolve(&base, location)
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedUrl))?;
    if url.scheme() == "http" {
        if url.host_str() != Some(IDM) || url.path() != IDM_LOGIN || url.fragment().is_some() {
            return Err(OAuthDiscoveryError::flow(
                OAuthDiscoveryDetail::UnexpectedUrl,
            ));
        }
        url.set_scheme("https")
            .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedUrl))?;
        let _ = url.set_port(None);
    }
    validate_trusted_swu_url(url.as_str(), Some(IDM), Some(IDM_LOGIN))?;
    Ok(url.into())
}

fn validate_auth_chain_target(raw: &str) -> Result<(), OAuthDiscoveryError> {
    let parsed = validate_trusted_swu_url(raw, None, None)?;
    if landing(&parsed) {
        return Ok(());
    }
    let host = parsed.host_str().unwrap_or("");
    if !is_allowed_auth_path(host, parsed.path()) {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::UnexpectedUrl,
        ));
    }
    let query = parse_unique_query(parsed.query())
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedResponse))?;
    if host == OFFICE && parsed.path() == SERVICE_RETURN {
        validate_office_service_return(&query)?;
    }
    Ok(())
}

fn validate_office_service_return(query: &Params) -> Result<(), OAuthDiscoveryError> {
    let valid_keys = (query.len() == 1 && query.contains_key("next"))
        || (query.len() == 2
            && query.contains_key("next")
            && query.get("ticket").is_some_and(|t| !t.is_empty()));
    if !valid_keys {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::CasTicketInvalid,
        ));
    }
    check_next(&query["next"])
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::CasTicketInvalid))
}

fn is_safe_oauth_param(val: &str, max_len: usize) -> bool {
    !val.is_empty() && val.len() <= max_len && val.bytes().all(|b| b.is_ascii_graphic())
}

fn validate_dingtalk_redirect_uri(raw: &str) -> Result<(), OAuthDiscoveryError> {
    let parsed = parse_strict_https_url(raw, &[OFFICE])
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedUrl))?;
    if parsed.path() != DINGTALK_CALLBACK_PATH
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::UnexpectedUrl,
        ));
    }
    Ok(())
}

fn validate_office_cas_hop(parsed: &Url) -> Result<bool, OAuthDiscoveryError> {
    if landing(parsed) {
        return Ok(true);
    }
    if parsed.fragment().is_some() {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::UnexpectedUrl,
        ));
    }
    match parsed.path() {
        "/cas/login" => {
            let _ = parse_unique_query(parsed.query())
                .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedResponse))?;
            Ok(true)
        }
        SERVICE_RETURN => {
            let query = parse_unique_query(parsed.query())
                .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedResponse))?;
            validate_office_service_return(&query)?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// Validate SWU CAS's redirect to DingTalk QR-connect and extract `appid`, `redirect_uri`, and `state`.
pub fn validate_dingtalk_qrconnect_url(
    raw: &str,
) -> Result<DingTalkQrConnectParams, OAuthDiscoveryError> {
    let parsed = parse_strict_https_url(raw, &[DINGTALK_OAPI_HOST])
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedUrl))?;
    if parsed.path() != DINGTALK_QRCONNECT_PATH || parsed.fragment().is_some() {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::UnexpectedUrl,
        ));
    }
    let q = parse_unique_query(parsed.query())
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedResponse))?;
    if q.get("response_type").map(String::as_str) != Some("code")
        || q.get("scope").map(String::as_str) != Some("snsapi_login")
    {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::InvalidOAuthState,
        ));
    }
    let appid = q
        .get("appid")
        .filter(|v| is_safe_oauth_param(v, 256))
        .ok_or_else(|| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::InvalidOAuthState))?
        .clone();
    let state = q
        .get("state")
        .filter(|v| is_safe_oauth_param(v, 512))
        .ok_or_else(|| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::InvalidOAuthState))?
        .clone();
    let redirect_uri = q
        .get("redirect_uri")
        .ok_or_else(|| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedUrl))?
        .clone();
    validate_dingtalk_redirect_uri(&redirect_uri)?;
    Ok(DingTalkQrConnectParams {
        appid,
        redirect_uri,
        state,
    })
}

/// Validate DingTalk's `sns_authorize` callback URL and extract `loginTmpCode`.
pub fn validate_dingtalk_sns_authorize_url(
    raw: &str,
    expected_appid: &str,
    expected_state: &str,
) -> Result<String, OAuthDiscoveryError> {
    if !is_safe_oauth_param(expected_appid, 256) || !is_safe_oauth_param(expected_state, 512) {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::InvalidOAuthState,
        ));
    }
    let parsed = parse_strict_https_url(raw, &[DINGTALK_OAPI_HOST])
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedUrl))?;
    if parsed.path() != DINGTALK_SNS_AUTH_PATH || parsed.fragment().is_some() {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::UnexpectedUrl,
        ));
    }
    let q = parse_unique_query(parsed.query())
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedResponse))?;
    if q.get("appid").map(String::as_str) != Some(expected_appid)
        || q.get("state").map(String::as_str) != Some(expected_state)
    {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::InvalidOAuthState,
        ));
    }
    if let Some(rt) = q.get("response_type")
        && rt != "code"
    {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::InvalidOAuthState,
        ));
    }
    if let Some(scope) = q.get("scope")
        && scope != "snsapi_login"
    {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::InvalidOAuthState,
        ));
    }
    if let Some(redirect_uri) = q.get("redirect_uri") {
        validate_dingtalk_redirect_uri(redirect_uri)?;
    }
    let login_tmp_code = q
        .get("loginTmpCode")
        .filter(|v| is_safe_oauth_param(v, 1024))
        .ok_or_else(|| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::InvalidOAuthState))?
        .clone();
    Ok(login_tmp_code)
}

/// Restrict DingTalk QR callback redirects strictly to verified DingTalk and SWU office hops.
pub fn validate_dingtalk_redirect_hop(
    raw: &str,
    expected_state: &str,
) -> Result<(), OAuthDiscoveryError> {
    if !is_safe_oauth_param(expected_state, 512) {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::InvalidOAuthState,
        ));
    }
    let parsed = parse_strict_https_url(raw, &[DINGTALK_OAPI_HOST, OFFICE])
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedUrl))?;
    match parsed.host_str() {
        Some(DINGTALK_OAPI_HOST) => {
            if parsed.path() != DINGTALK_SNS_AUTH_PATH || parsed.fragment().is_some() {
                return Err(OAuthDiscoveryError::flow(
                    OAuthDiscoveryDetail::UnexpectedUrl,
                ));
            }
            let q = parse_unique_query(parsed.query())
                .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedResponse))?;
            if let Some(state) = q.get("state")
                && state != expected_state
            {
                return Err(OAuthDiscoveryError::flow(
                    OAuthDiscoveryDetail::InvalidOAuthState,
                ));
            }
            if let Some(redirect_uri) = q.get("redirect_uri") {
                validate_dingtalk_redirect_uri(redirect_uri)?;
            }
            Ok(())
        }
        Some(OFFICE) => {
            if validate_office_cas_hop(&parsed)? {
                return Ok(());
            }
            if parsed.path() == DINGTALK_CALLBACK_PATH {
                let q = parse_unique_query(parsed.query()).map_err(|_| {
                    OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedResponse)
                })?;
                if q.get("state").map(String::as_str) != Some(expected_state) {
                    return Err(OAuthDiscoveryError::flow(
                        OAuthDiscoveryDetail::InvalidOAuthState,
                    ));
                }
                if !q.get("code").is_some_and(|c| is_safe_oauth_param(c, 1024)) {
                    return Err(OAuthDiscoveryError::flow(
                        OAuthDiscoveryDetail::UnexpectedResponse,
                    ));
                }
                return Ok(());
            }
            Err(OAuthDiscoveryError::flow(
                OAuthDiscoveryDetail::UnexpectedUrl,
            ))
        }
        _ => Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::UnexpectedUrl,
        )),
    }
}

/// Restrict CAS-cookie login redirects strictly to `of.swu.edu.cn` CAS/service-return/landing hops.
pub fn validate_office_cookie_redirect_hop(raw: &str) -> Result<(), OAuthDiscoveryError> {
    let parsed = parse_strict_https_url(raw, &[OFFICE])
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedUrl))?;
    if validate_office_cas_hop(&parsed)? {
        Ok(())
    } else {
        Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::UnexpectedUrl,
        ))
    }
}

/// Validate `of.swu.edu.cn/cas/oauth/callback/SWU_CAS2_FEDERAL` hops against the discovered OAuth `state`.
///
/// Returns `Ok(true)` when `raw` is a verified federated CAS OAuth callback hop with matching `state`
/// and a non-empty safe `code`; returns `Ok(false)` for other trusted hops; fails closed on tampering.
pub fn validate_cas_oauth_callback_hop(
    raw: &str,
    expected_state: &str,
) -> Result<bool, OAuthDiscoveryError> {
    let parsed = validate_trusted_swu_url(raw, None, None)?;
    if parsed.host_str() != Some(OFFICE) || parsed.path() != CAS_CALLBACK {
        return Ok(false);
    }
    if !is_safe_oauth_param(expected_state, 512) {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::InvalidOAuthState,
        ));
    }
    let q = parse_unique_query(parsed.query())
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedResponse))?;
    if q.get("state").map(String::as_str) != Some(expected_state) {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::InvalidOAuthState,
        ));
    }
    if !q.get("code").is_some_and(|c| is_safe_oauth_param(c, 1024)) {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::UnexpectedResponse,
        ));
    }
    Ok(true)
}

/// Resolve and validate one hop inside an authentication redirect chain.
pub fn resolve_auth_chain_hop(
    response_url: &str,
    status: u16,
    location: Option<&str>,
) -> Result<AuthRedirectTarget, OAuthDiscoveryError> {
    if !is_redirect_status(status) {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::UnexpectedStatus,
        ));
    }
    let location = location
        .filter(|s| !s.is_empty())
        .ok_or_else(|| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedResponse))?;
    let base = trusted(response_url, false)
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedUrl))?;
    let raw_target = resolve_raw_location(&base, location)
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedUrl))?;

    if service_return_fragment_ticket(&raw_target).is_some() {
        let mut stripped = trusted(&raw_target, false)
            .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedUrl))?;
        stripped.set_fragment(None);
        return Ok(AuthRedirectTarget::FragmentTicket {
            request_url: stripped.into(),
            raw_url: raw_target,
        });
    }

    let target = match validate_trusted_swu_url(&raw_target, None, None) {
        Ok(_) => raw_target,
        Err(_) => {
            let mut parsed = trusted(&raw_target, true)
                .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedUrl))?;
            if parsed.scheme() == "http"
                && parsed.host_str() == Some(IDM)
                && is_allowed_auth_path(IDM, parsed.path())
                && parsed.fragment().is_none()
            {
                parsed
                    .set_scheme("https")
                    .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedUrl))?;
                let _ = parsed.set_port(None);
                validate_trusted_swu_url(parsed.as_str(), None, None)?;
                parsed.into()
            } else if parsed.scheme() == "https"
                && parsed.host_str() == Some(OFFICE)
                && parsed.path() == SERVICE_RETURN
                && parsed.fragment() == Some("/casLogin?from=/appCenter")
            {
                parsed.set_fragment(None);
                validate_trusted_swu_url(parsed.as_str(), None, None)?;
                parsed.into()
            } else {
                return Err(OAuthDiscoveryError::flow(
                    OAuthDiscoveryDetail::UnexpectedUrl,
                ));
            }
        }
    };

    validate_auth_chain_target(&target)?;
    Ok(AuthRedirectTarget::Url(target))
}

pub fn validate_oauth_authorize_url(url: &str) -> Result<(String, String), OAuthDiscoveryError> {
    let parsed = validate_trusted_swu_url(url, Some(CAS), Some("/cas/oauth2.0/authorize"))?;
    let q = exact_query(
        parsed.query(),
        &[
            "response_type",
            "client_id",
            "redirect_uri",
            "state",
            "scope",
        ],
    )
    .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedResponse))?;
    if q["response_type"] != "code" || q["client_id"].is_empty() || q["scope"].is_empty() {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::InvalidOAuthState,
        ));
    }
    let state = &q["state"];
    if !(16..=512).contains(&state.len())
        || !state
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._~-".contains(&b))
    {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::InvalidOAuthState,
        ));
    }
    let callback_url = q["redirect_uri"].clone();
    let parsed_cb = validate_trusted_swu_url(&callback_url, Some(OFFICE), Some(CAS_CALLBACK))?;
    if parsed_cb.query().is_some() {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::UnexpectedUrl,
        ));
    }
    Ok((state.clone(), callback_url))
}

pub fn validate_cas_login_url(url: &str, authorize_url: &str) -> Result<(), OAuthDiscoveryError> {
    let parsed = validate_trusted_swu_url(url, Some(CAS), Some("/cas/login"))?;
    let q = exact_query(parsed.query(), &["service", "originalRequestUrl"])
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedResponse))?;
    let svc = validate_trusted_swu_url(&q["service"], Some(CAS), Some(TICKET_CALLBACK))?;
    if svc.query().is_some() {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::UnexpectedUrl,
        ));
    }
    if q["originalRequestUrl"] != authorize_url {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::InvalidOAuthState,
        ));
    }
    Ok(())
}

pub fn discover_federated_cas_login_url(
    cas_login_url: &str,
    html: &str,
) -> Result<String, OAuthDiscoveryError> {
    let dom = HtmlDocument::parse_document(html);
    let declarations: usize = dom
        .elements()
        .filter(|el| el.tag_name() == "script")
        .map(|s| FEDERATION.find_iter(&s.text()).count())
        .sum();
    if declarations != 1 {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::UnexpectedResponse,
        ));
    }
    let parsed = validate_trusted_swu_url(cas_login_url, Some(CAS), Some("/cas/login"))?;
    let raw_query = parsed.query().unwrap_or("");
    let existing = parse_unique_query(Some(raw_query))
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedResponse))?;
    if existing.contains_key("federalEnable") {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::InvalidOAuthState,
        ));
    }
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in url::form_urlencoded::parse(raw_query.as_bytes()) {
        serializer.append_pair(&k, &v);
    }
    serializer.append_pair("federalEnable", "true");
    let new_query = serializer.finish();
    let mut rebuilt = parsed;
    rebuilt.set_query(Some(&new_query));
    Ok(rebuilt.into())
}

pub fn build_idm_authorize_url(cas_login_url: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("service", "initService")
        .append_pair("response_type", "code")
        .append_pair("client_id", IDM_OAUTH_CLIENT_ID)
        .append_pair("scope", IDM_OAUTH_SCOPE)
        .append_pair("redirect_uri", cas_login_url)
        .append_pair("decision", "Allow")
        .finish();
    format!("{IDM_AUTHORIZE_URL}?{query}")
}

fn check_idm_goto(raw: &str, expected: &Params) -> InputResult<()> {
    let url = endpoint(raw, IDM, IDM_AUTH, true)?;
    require(exact_query(url.query(), IDM_KEYS)? == *expected)
}

pub fn validate_idm_login_url(
    url: &str,
    expected_authorize_url: &str,
) -> Result<(), OAuthDiscoveryError> {
    let parsed = validate_trusted_swu_url(url, Some(IDM), Some(IDM_LOGIN))?;
    let q = exact_query(parsed.query(), &["realm", "service", "goto"])
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::UnexpectedResponse))?;
    if q["realm"] != "/" || q["service"] != "initService" {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::InvalidOAuthState,
        ));
    }
    let expected_url = validate_trusted_swu_url(expected_authorize_url, Some(IDM), Some(IDM_AUTH))?;
    let expected = exact_query(expected_url.query(), IDM_KEYS)
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::LoginFormInvalid))?;
    check_idm_goto(&q["goto"], &expected)
        .map_err(|_| OAuthDiscoveryError::flow(OAuthDiscoveryDetail::LoginFormInvalid))
}

fn unique<T>(mut items: impl Iterator<Item = T>) -> InputResult<T> {
    let first = items.next().ok_or(OAuthInputError)?;
    require(items.next().is_none())?;
    Ok(first)
}

struct ParsedLoginPage {
    form_action: String,
    hidden_fields: BTreeMap<String, String>,
    code_random: String,
    captcha_url: String,
}

fn extract_login_page(html: &str, page: &Url, expected: &Params) -> InputResult<ParsedLoginPage> {
    let dom = HtmlDocument::parse_document(html);
    let form = unique(
        dom.elements()
            .filter(|el| el.tag_name() == "form" && el.attr("name") == Some("Login")),
    )?;
    require(
        form.attr("method")
            .is_some_and(|s| s.eq_ignore_ascii_case("post")),
    )?;
    let action = resolve(page, form.attr("action").ok_or(OAuthInputError)?)?;
    require(
        endpoint(action.as_str(), IDM, IDM_LOGIN, false)?
            .query()
            .is_none(),
    )?;
    let mut values = BTreeMap::new();
    for el in form
        .descendant_elements()
        .filter(|el| el.tag_name() == "input" && el.attr("name").is_some())
    {
        let name = el.attr("name").unwrap_or("");
        if name.is_empty() {
            continue;
        }
        require(
            name.len() <= 64
                && name.as_bytes()[0].is_ascii_alphabetic()
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c)),
        )?;
        require(
            el.attr("type")
                .is_some_and(|t| t.eq_ignore_ascii_case("hidden")),
        )?;
        require(
            values
                .insert(name.to_owned(), el.attr("value").unwrap_or("").to_owned())
                .is_none(),
        )?;
    }
    require(FORM_KEYS.iter().all(|name| values.contains_key(*name)))?;
    require(values["encoded"] == "true" && !values["SunQueryParamsString"].is_empty())?;
    let goto = STANDARD
        .decode(&values["goto"])
        .map_err(|_| OAuthInputError)?;
    check_idm_goto(
        std::str::from_utf8(&goto).map_err(|_| OAuthInputError)?,
        expected,
    )?;
    let code_random = unique(
        dom.elements()
            .filter(|el| el.tag_name() == "input" && el.attr("id") == Some("codeRandom")),
    )?
    .attr("value")
    .filter(|v| !v.is_empty())
    .ok_or(OAuthInputError)?
    .to_owned();
    let image = resolve(
        page,
        unique(
            dom.elements()
                .filter(|el| el.tag_name() == "img" && el.attr("id") == Some("kaptchaImage")),
        )?
        .attr("src")
        .ok_or(OAuthInputError)?,
    )?;
    require(
        endpoint(image.as_str(), IDM, "/am/validate.code", false)?
            .query()
            .is_none(),
    )?;
    Ok(ParsedLoginPage {
        form_action: action.into(),
        hidden_fields: values,
        code_random,
        captcha_url: image.into(),
    })
}

/// Parse exactly one server-provided IDM password form.
pub fn parse_login_form(
    html: &str,
    page_url: &str,
    state: &str,
    cas_callback_url: &str,
    expected_authorize_url: &str,
) -> Result<OAuthFlow, OAuthDiscoveryError> {
    let page = validate_trusted_swu_url(page_url, Some(IDM), Some(IDM_LOGIN))?;
    let expected_url = validate_trusted_swu_url(expected_authorize_url, Some(IDM), Some(IDM_AUTH))?;
    let expected = exact_query(expected_url.query(), IDM_KEYS)
        .map_err(|_| OAuthDiscoveryError::login_form())?;
    let parsed = extract_login_page(html, &page, &expected)
        .map_err(|_| OAuthDiscoveryError::login_form())?;
    Ok(OAuthFlow {
        login_page_url: page_url.to_owned(),
        form_action: parsed.form_action,
        hidden_fields: parsed.hidden_fields,
        state: state.to_owned(),
        code_random: parsed.code_random,
        captcha_url: parsed.captcha_url,
        cas_callback_url: cas_callback_url.to_owned(),
    })
}

/// Overlay credentials onto the server-provided hidden login fields.
pub fn build_login_form_data(
    flow: &OAuthFlow,
    encrypted_username: &str,
    encrypted_password: &str,
    captcha: &str,
) -> BTreeMap<String, String> {
    let mut data = flow.hidden_fields.clone();
    data.insert("IDToken1".to_owned(), encrypted_username.to_owned());
    data.insert("IDToken2".to_owned(), encrypted_password.to_owned());
    data.insert("IDToken3".to_owned(), String::new());
    data.insert("validateCode".to_owned(), captcha.to_owned());
    data
}

/// Build the CAS callback URL from the server-discovered callback URL and state.
pub fn build_cas_callback_url(
    flow: &OAuthFlow,
    transformed_ticket: &str,
) -> Result<String, OAuthDiscoveryError> {
    let parsed_cb =
        validate_trusted_swu_url(&flow.cas_callback_url, Some(OFFICE), Some(CAS_CALLBACK))?;
    if parsed_cb.query().is_some() {
        return Err(OAuthDiscoveryError::flow(
            OAuthDiscoveryDetail::UnexpectedUrl,
        ));
    }
    let code = format!("{transformed_ticket}@@hxbeat");
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("code", &code)
        .append_pair("state", &flow.state)
        .finish();
    Ok(format!("{}?{query}", flow.cas_callback_url))
}

/// Validate the full sequence as supplied data. Nothing is fetched or submitted.
pub fn validate_discovery_trace(trace: &[DiscoveryHop<'_>]) -> InputResult<()> {
    require((5..=7).contains(&trace.len()))?;
    for hop in trace {
        require(hop.request == hop.response_url)?;
    }
    let entry = endpoint(trace[0].request, OFFICE, ENTRY, false)?;
    let service = exact_query(entry.query(), &["service"])?;
    let back = endpoint(&service["service"], OFFICE, SERVICE_RETURN, false)?;
    check_next(&exact_query(back.query(), &["next"])?["next"])?;
    check_redirect(&trace[0], &trace[1], false)?;
    let auth = endpoint(trace[1].request, CAS, "/cas/oauth2.0/authorize", false)?;
    let q = exact_query(
        auth.query(),
        &[
            "client_id",
            "response_type",
            "scope",
            "state",
            "redirect_uri",
        ],
    )?;
    require(q["response_type"] == "code" && !q["scope"].is_empty() && !q["client_id"].is_empty())?;
    require(
        (16..=512).contains(&q["state"].len())
            && q["state"]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._~-".contains(&b)),
    )?;
    require(
        endpoint(&q["redirect_uri"], OFFICE, CAS_CALLBACK, false)?
            .query()
            .is_none(),
    )?;
    check_redirect(&trace[1], &trace[2], false)?;
    let login = endpoint(trace[2].request, CAS, "/cas/login", false)?;
    let q = exact_query(login.query(), &["service", "originalRequestUrl"])?;
    require(
        endpoint(&q["service"], CAS, TICKET_CALLBACK, false)?
            .query()
            .is_none()
            && q["originalRequestUrl"] == trace[1].request,
    )?;
    require(trace[2].status == 200 && trace[2].location.is_none())?;
    let dom = HtmlDocument::parse_document(trace[2].html);
    let declarations: usize = dom
        .elements()
        .filter(|el| el.tag_name() == "script")
        .map(|s| FEDERATION.find_iter(&s.text()).count())
        .sum();
    require(declarations == 1)?;
    let idm = endpoint(trace[3].request, IDM, IDM_AUTH, false)?;
    let expected = exact_query(idm.query(), IDM_KEYS)?;
    require(
        expected["service"] == "initService"
            && expected["response_type"] == "code"
            && expected["client_id"] == IDM_OAUTH_CLIENT_ID
            && expected["scope"] == IDM_OAUTH_SCOPE
            && expected["decision"] == "Allow",
    )?;
    let callback = endpoint(&expected["redirect_uri"], CAS, "/cas/login", false)?;
    let mut bound = q;
    bound.insert("federalEnable".into(), "true".into());
    require(
        exact_query(
            callback.query(),
            &["service", "originalRequestUrl", "federalEnable"],
        )? == bound,
    )?;
    for i in 4..trace.len() {
        check_redirect(&trace[i - 1], &trace[i], true)?;
        let page = endpoint(trace[i].request, IDM, IDM_LOGIN, false)?;
        let q = exact_query(page.query(), &["service", "realm", "goto"])?;
        require(q["service"] == "initService" && q["realm"] == "/")?;
        check_idm_goto(&q["goto"], &expected)?;
        if i + 1 == trace.len() {
            require(trace[i].status == 200 && trace[i].location.is_none())?;
            return extract_login_page(trace[i].html, &page, &expected).map(|_| ());
        }
    }
    Err(OAuthInputError)
}
