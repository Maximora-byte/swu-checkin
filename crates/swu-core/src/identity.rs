//! Helpers for SWU's optional student identity selection page.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::Regex;

use crate::auth::AuthFailureReason;
use crate::html_dom::HtmlDocument;
use crate::oauth_flow::{OAuthDiscoveryDetail, OAuthDiscoveryError};

static CODES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:var|let|const)\s+defaultCodes\s*=\s*['"]([^'"]*)['"]"#).unwrap()
});

const PROGRAM_OWNED_FIELDS: &[&str] = &["IDToken1", "IDToken2", "IDToken3", "goto"];
const SERVER_FIELD_DEFAULTS: &[(&str, &str)] = &[
    ("gotoOnFail", ""),
    ("SunQueryParamsString", ""),
    ("encoded", "true"),
    ("gx_charset", "UTF-8"),
];

pub fn choose_identity_code(html: &str) -> Option<String> {
    let page = HtmlDocument::parse_document(html);
    page.elements().find(|el| {
        el.attr("name") == Some("identityDefault") || el.attr("id") == Some("identityDefault")
    })?;
    let mut choices = None;
    for element in page.elements().filter(|el| el.tag_name() == "script") {
        let source = element.text();
        for m in CODES.captures_iter(&source) {
            if choices.replace(m[1].to_owned()).is_some() {
                return None;
            }
        }
    }
    let choices = choices?;
    let mut first = None;
    for item in choices.split(';') {
        let Some((code, label)) = item.split_once(':') else {
            continue;
        };
        let code = code.trim();
        if code.is_empty() {
            continue;
        }
        first.get_or_insert(code);
        let combined = format!("{code} {label}").to_ascii_lowercase();
        if ["yanjiusheng", "研究生", "硕士", "博士"]
            .iter()
            .any(|key| combined.contains(key))
        {
            return Some(code.to_owned());
        }
    }
    first.map(str::to_owned)
}

fn is_valid_field_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.as_bytes()[0].is_ascii_alphabetic()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
}

/// Build the IDM form payload for a selected identity.
///
/// The page owns only non-reserved hidden metadata. Authentication-critical
/// fields are supplied by the client and can never be overridden by HTML inputs.
pub fn identity_selection_data(
    html: &str,
    identity_code: &str,
    goto_value: &str,
) -> Result<BTreeMap<String, String>, OAuthDiscoveryError> {
    let dom = HtmlDocument::parse_document(html);
    let mut forms = dom
        .elements()
        .filter(|el| el.tag_name() == "form" && el.attr("name") == Some("Login"));
    let form = forms.next().ok_or_else(|| {
        OAuthDiscoveryError::new(
            AuthFailureReason::OAuthFlowChanged,
            Some(OAuthDiscoveryDetail::IdentityFormInvalid),
        )
    })?;
    if forms.next().is_some() {
        return Err(OAuthDiscoveryError::new(
            AuthFailureReason::OAuthFlowChanged,
            Some(OAuthDiscoveryDetail::IdentityFormInvalid),
        ));
    }

    let mut server_fields: BTreeMap<String, String> = SERVER_FIELD_DEFAULTS
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let mut seen_fields = BTreeSet::new();

    for input in form
        .descendant_elements()
        .filter(|el| el.tag_name() == "input")
    {
        let Some(name) = input.attr("name") else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        if !is_valid_field_name(name) || !seen_fields.insert(name) {
            return Err(OAuthDiscoveryError::new(
                AuthFailureReason::OAuthFlowChanged,
                Some(OAuthDiscoveryDetail::IdentityFormInvalid),
            ));
        }
        if PROGRAM_OWNED_FIELDS.contains(&name) {
            continue;
        }
        if !input
            .attr("type")
            .is_some_and(|t| t.eq_ignore_ascii_case("hidden"))
        {
            continue;
        }
        server_fields.insert(
            name.to_owned(),
            input.attr("value").unwrap_or("").to_owned(),
        );
    }

    server_fields.insert("IDToken1".to_owned(), identity_code.to_owned());
    server_fields.insert("IDToken2".to_owned(), String::new());
    server_fields.insert("IDToken3".to_owned(), String::new());
    server_fields.insert("goto".to_owned(), goto_value.to_owned());
    Ok(server_fields)
}
