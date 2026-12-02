//! Validate already-received authentication pages and URL traces without I/O.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::LazyLock;

use base64::{Engine, engine::general_purpose::STANDARD};
use regex::Regex;
use url::Url;

use crate::html_dom::HtmlDocument;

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

// Raw URLs, HTML and hidden inputs have no Debug or Display representation.
#[derive(Clone, Copy)]
pub struct DiscoveryHop<'a> {
    pub request: &'a str,
    pub response_url: &'a str,
    pub status: u16,
    pub location: Option<&'a str>,
    pub html: &'a str,
}

type Result<T> = std::result::Result<T, OAuthInputError>;
type Params = BTreeMap<String, String>;

fn require(ok: bool) -> Result<()> {
    ok.then_some(()).ok_or(OAuthInputError)
}

fn check_raw(s: &str) -> Result<()> {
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

fn trusted(raw: &str, legacy: bool) -> Result<Url> {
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

fn endpoint(raw: &str, host: &str, path: &str, legacy: bool) -> Result<Url> {
    let url = trusted(raw, legacy)?;
    require(url.host_str() == Some(host) && url.path() == path && url.fragment().is_none())?;
    Ok(url)
}

fn exact_query(raw: Option<&str>, keys: &[&str]) -> Result<Params> {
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
    require(keys.len() == params.len() && keys.iter().all(|k| params.contains_key(*k)))?;
    Ok(params)
}

fn check_next(raw: &str) -> Result<()> {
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

/// Report whether a ticket occurs in a recognized URL shape without exposing its value.
pub fn validate_ticket_url(raw: &str) -> Result<()> {
    let url = trusted(raw, false)?;
    if landing(&url) {
        return Ok(());
    }
    match (url.host_str(), url.path(), url.fragment()) {
        (Some(CAS), TICKET_CALLBACK, None) => {
            require(!exact_query(url.query(), &["ticket"])?["ticket"].is_empty())
        }
        (Some(OFFICE), SERVICE_RETURN, None) => {
            let q = exact_query(url.query(), &["next", "ticket"])?;
            check_next(&q["next"])?;
            require(!q["ticket"].is_empty())
        }
        (Some(OFFICE), SERVICE_RETURN, Some(fragment)) => {
            check_next(&exact_query(url.query(), &["next"])?["next"])?;
            let fields = fragment.strip_prefix("/casLogin?").ok_or(OAuthInputError)?;
            require(!fields.contains('#'))?;
            let q = exact_query(Some(fields), &["from", "ticket"])?;
            require(q["from"] == "/appCenter" && !q["ticket"].is_empty())
        }
        _ => Err(OAuthInputError),
    }
}

/// Recognize only the two exceptional HTTP statuses documented for ticket callbacks.
pub fn validate_callback(status: u16, raw: &str) -> Result<()> {
    match status {
        412 => {
            endpoint(raw, CAS, TICKET_CALLBACK, false)?;
            validate_ticket_url(raw)
        }
        404 => require(landing(&trusted(raw, false)?)),
        _ => Err(OAuthInputError),
    }
}

fn resolve(base: &Url, location: &str) -> Result<Url> {
    check_raw(location)?;
    if location.contains("://") && !location.starts_with('/') {
        return trusted(location, true);
    }
    require(location.starts_with('/') && !location.starts_with("//"))?;
    trusted(
        &format!("{}{}", base.origin().ascii_serialization(), location),
        true,
    )
}

fn check_redirect(hop: &DiscoveryHop<'_>, target: &DiscoveryHop<'_>, legacy: bool) -> Result<()> {
    require(matches!(hop.status, 301 | 302 | 303 | 307 | 308))?;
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

fn check_idm_goto(raw: &str, expected: &Params) -> Result<()> {
    let url = endpoint(raw, IDM, IDM_AUTH, true)?;
    require(exact_query(url.query(), IDM_KEYS)? == *expected)
}

fn unique<T>(mut items: impl Iterator<Item = T>) -> Result<T> {
    let first = items.next().ok_or(OAuthInputError)?;
    require(items.next().is_none())?;
    Ok(first)
}

fn check_login_page(html: &str, page: &Url, expected: &Params) -> Result<()> {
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
                .insert(name, el.attr("value").unwrap_or(""))
                .is_none(),
        )?;
    }
    require(FORM_KEYS.iter().all(|name| values.contains_key(name)))?;
    require(values["encoded"] == "true" && !values["SunQueryParamsString"].is_empty())?;
    let goto = STANDARD
        .decode(values["goto"])
        .map_err(|_| OAuthInputError)?;
    check_idm_goto(
        std::str::from_utf8(&goto).map_err(|_| OAuthInputError)?,
        expected,
    )?;
    require(
        unique(
            dom.elements()
                .filter(|el| el.tag_name() == "input" && el.attr("id") == Some("codeRandom")),
        )?
        .attr("value")
        .is_some_and(|v| !v.is_empty()),
    )?;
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
    )
}

/// Validate the full sequence as supplied data. Nothing is fetched or submitted.
pub fn validate_discovery_trace(trace: &[DiscoveryHop<'_>]) -> Result<()> {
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
            && expected["client_id"] == "7c1zokoljl9bbiho6yuo"
            && expected["scope"] == "uid cn userIdCode"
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
            return check_login_page(trace[i].html, &page, &expected);
        }
    }
    Err(OAuthInputError)
}
