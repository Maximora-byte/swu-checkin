//! Read identity choices from an already-received HTML page.

use std::sync::LazyLock;

use regex::Regex;

use crate::html_dom::HtmlDocument;

static CODES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:var|let|const)\s+defaultCodes\s*=\s*['"]([^'"]*)['"]"#).unwrap()
});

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
