use serde_json::Value;
use swu_core::identity::choose_identity_code;
use swu_core::oauth_flow::{
    DiscoveryHop, validate_callback, validate_discovery_trace, validate_ticket_url,
};

fn fixtures() -> Value {
    serde_json::from_str(include_str!(
        "../../../tests/contract/golden/oauth_fixtures.json"
    ))
    .unwrap()
}

fn hops(discovery: &Value) -> Vec<DiscoveryHop<'_>> {
    discovery["responses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| DiscoveryHop {
            request: row["request"].as_str().unwrap(),
            response_url: row["response_url"].as_str().unwrap(),
            status: row["status"].as_u64().unwrap() as u16,
            location: row["location"].as_str(),
            html: row["html"].as_str().unwrap(),
        })
        .collect()
}

#[test]
fn validates_recorded_discovery_callbacks_tickets_and_identity() {
    let cases = fixtures();
    let discovery = &cases["discovery"];
    let trace = hops(discovery);
    validate_discovery_trace(&trace).unwrap();
    assert_eq!(
        trace.last().unwrap().request,
        discovery["expected_login_page"]
    );
    assert!(
        trace
            .last()
            .unwrap()
            .request
            .starts_with(discovery["expected_form_action"].as_str().unwrap())
    );
    for row in cases["callbacks"].as_array().unwrap() {
        assert_eq!(
            validate_callback(
                row["status"].as_u64().unwrap() as u16,
                row["url"].as_str().unwrap()
            )
            .is_ok(),
            row["accepted"].as_bool().unwrap()
        );
    }
    for row in cases["tickets"].as_array().unwrap() {
        assert_eq!(
            validate_ticket_url(row["url"].as_str().unwrap()).is_ok(),
            !row["expected"].is_null()
        );
    }
    assert_eq!(
        choose_identity_code(cases["identity"]["html"].as_str().unwrap()).as_deref(),
        cases["identity"]["expected"].as_str()
    );
}

#[test]
fn rejects_inconsistent_hops_and_tampered_form_with_fixed_diagnostics() {
    let cases = fixtures();
    let trace = hops(&cases["discovery"]);
    for i in 0..trace.len() {
        let mut altered = trace.clone();
        altered[i].response_url = "https://untrusted.invalid/sentinel";
        let err = validate_discovery_trace(&altered).unwrap_err();
        assert!(!format!("{err} {err:?}").contains("sentinel"));
    }
    let html = trace[4].html;
    for altered_html in [
        html.replace(
            "action=\"/am/UI/Login\"",
            "action=\"https://untrusted.invalid/sentinel\"",
        ),
        html.replace("name=\"encoded\"", "name=\"goto\""),
        html.replace("aHR0cDov", "aHR0cXov"),
        html.replace("type=\"hidden\"", "type=\"text\""),
    ] {
        let mut altered = trace.clone();
        altered[4].html = &altered_html;
        assert!(validate_discovery_trace(&altered).is_err());
    }
}

#[test]
fn rejects_ambiguous_ticket_locations_and_identity_pages() {
    for url in [
        "https://@uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize?ticket=fixture",
        "https://uaaap.swu.edu.cn/cas/oauth2.0/wrong/../callbackAuthorize?ticket=fixture",
        "https://uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize?ticket=fixture&%74icket=duplicate",
        "https://uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize?ticket=fixture#wrong",
        "https://haaap.invalid/&ticket=fixture",
    ] {
        assert!(validate_ticket_url(url).is_err());
    }
    assert!(choose_identity_code("<script>var defaultCodes='a:测试'</script>").is_none());
}

#[test]
fn html_dom_edge_cases_for_login_forms_entities_scripts_and_identity() {
    let cases = fixtures();
    let trace = hops(&cases["discovery"]);
    let login_html = trace[4].html;

    // 1. An <input> outside <form name="Login"> must NOT count as part of the login form.
    let outside_input = login_html.replace(
        "<input type=\"hidden\" name=\"encoded\" value=\"true\">",
        "",
    ) + "<input type=\"hidden\" name=\"encoded\" value=\"true\">";
    {
        let mut altered = trace.clone();
        altered[4].html = &outside_input;
        assert!(validate_discovery_trace(&altered).is_err());
    }
    let extra_outside_text_input =
        format!("{login_html}<input type=\"text\" name=\"usernameOutside\" value=\"ok\">");
    {
        let mut altered = trace.clone();
        altered[4].html = &extra_outside_text_input;
        validate_discovery_trace(&altered).unwrap();
    }

    // 2. Duplicate <form name="Login"> must be rejected.
    let duplicate_form =
        format!("{login_html}<form name=\"Login\" method=\"post\" action=\"/am/UI/Login\"></form>");
    {
        let mut altered = trace.clone();
        altered[4].html = &duplicate_form;
        assert!(validate_discovery_trace(&altered).is_err());
    }

    // 3. HTML entities in attribute values (action and src) must be decoded before URL validation.
    let entity_action_and_src = login_html
        .replace(
            "action=\"/am/UI/Login\"",
            "action=\"&#x2f;am&#x2f;UI&#x2f;Login\"",
        )
        .replace(
            "src=\"/am/validate.code\"",
            "src=\"&#47;am&#47;validate.code\"",
        );
    {
        let mut altered = trace.clone();
        altered[4].html = &entity_action_and_src;
        validate_discovery_trace(&altered).unwrap();
    }
    let entity_query_in_action = login_html.replace(
        "action=\"/am/UI/Login\"",
        "action=\"/am/UI/Login?a=1&amp;b=2\"",
    );
    {
        let mut altered = trace.clone();
        altered[4].html = &entity_query_in_action;
        assert!(validate_discovery_trace(&altered).is_err());
    }

    // 4. Malformed / unclosed tags around valid form still parse cleanly without panicking.
    let malformed_wrapper = format!("<div><span><p>{login_html}</div>");
    {
        let mut altered = trace.clone();
        altered[4].html = &malformed_wrapper;
        validate_discovery_trace(&altered).unwrap();
    }

    // 5. <script> federation text concatenation and duplicate declaration rejection.
    let multi_script_duplicate = format!(
        "{}<script>window.location.href = url + \"federalEnable=true\";</script>",
        trace[2].html
    );
    {
        let mut altered = trace.clone();
        altered[2].html = &multi_script_duplicate;
        assert!(validate_discovery_trace(&altered).is_err());
    }

    // 6. Identity page matching by id="identityDefault" vs name="identityDefault",
    //    and rejecting duplicate defaultCodes across multiple <script> blocks.
    assert_eq!(
        choose_identity_code(
            "<div id=\"identityDefault\"></div><script>const defaultCodes = 'u:本科生;g:硕士';</script>"
        )
        .as_deref(),
        Some("g")
    );
    assert_eq!(
        choose_identity_code(
            "<input name=\"identityDefault\"><script>let defaultCodes = 'u:本科生;t:教职工';</script>"
        )
        .as_deref(),
        Some("u")
    );
    assert!(
        choose_identity_code(
            "<input id=\"identityDefault\"><script>var defaultCodes = 'u:本科生';</script><script>var defaultCodes = 'p:研究生';</script>"
        )
        .is_none()
    );
}
