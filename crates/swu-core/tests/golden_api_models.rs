use chrono::DateTime;
use serde_json::{Value, json};
use swu_core::api_models::{
    DormitoryInfo, LeaveRecords, StudentProfile, Transition, business_response_succeeded,
};
use swu_core::status::VacationStatus;

#[test]
fn read_only_models_match_all_golden_cases() {
    let fixtures: Value = serde_json::from_str(include_str!(
        "../../../tests/contract/golden/api_models.json"
    ))
    .unwrap();
    for case in fixtures["student"].as_array().unwrap() {
        let profile = StudentProfile::from_response(&case["input"]).unwrap();
        assert_eq!(profile.student_id, case["expected"]["student_id"]);
    }
    for case in fixtures["dormitory"].as_array().unwrap() {
        let info = DormitoryInfo::from_response(&case["input"]).ok();
        assert_eq!(
            info.map(|d| json!({"latitude": d.latitude, "longitude": d.longitude,
            "building": d.building, "room": d.room}))
                .unwrap_or(Value::Null),
            case["expected"]
        );
        let address = DormitoryInfo::extract_address_for_map_fallback(&case["input"]);
        assert_eq!(
            address
                .map(|a| json!({"building":a.building, "room":a.room}))
                .unwrap_or(Value::Null),
            case["fallback"]
        );
    }
    for case in fixtures["transitions"].as_array().unwrap() {
        let transition = Transition::from_response(&case["input"]).unwrap();
        let Some(task) = transition else {
            assert!(case["expected"].is_null());
            continue;
        };
        assert_eq!(
            json!({"record_id":task.record_id, "form_id":task.form_id,"checkin_status":task.checkin_status}),
            case["expected"]
        );
        assert_eq!(task.is_checked_in(), case["id"] == "checked");
        if case.get("pending_error").is_some() {
            assert!(task.require_pending().is_err());
        } else if let Some(expected) = case.get("pending") {
            let pending = task.require_pending().unwrap();
            assert_eq!(
                json!({"record_id":pending.record_id,"form_id":pending.form_id}),
                *expected
            );
        }
    }
    for case in fixtures["leave"].as_array().unwrap() {
        let now = DateTime::parse_from_rfc3339(case["now"].as_str().unwrap()).unwrap();
        let mut records = LeaveRecords::default();
        for page in case["pages"].as_array().unwrap() {
            let page_items = page["data"]["records"].as_array().unwrap();
            assert_eq!(
                LeaveRecords::from_response(page).unwrap().evaluate(now),
                LeaveRecords::from_items(page_items).evaluate(now)
            );
            records.extend(LeaveRecords::from_response(page).unwrap());
        }
        let expected = match case["expected"].as_str().unwrap() {
            "active_leave" => VacationStatus::ActiveLeave,
            "no_active_leave" => VacationStatus::NoActiveLeave,
            "unknown" => VacationStatus::Unknown,
            _ => panic!("invalid fixture"),
        };
        assert_eq!(records.evaluate(now), expected);
    }
    for case in fixtures["submission"].as_array().unwrap() {
        assert_eq!(
            business_response_succeeded(&case["input"]),
            case["expected"].as_bool().unwrap()
        );
    }
}

#[test]
fn invalid_types_and_location_candidates_fail_closed() {
    assert!(StudentProfile::from_response(&json!({"data":{"subject":{"username":true}}})).is_err());
    for record in [
        json!({"qdzt":" 已签到"}),
        json!({"qdzt":"未签到","id":true}),
        json!({"qdzt":"未签到","formId":null}),
        json!({"qdzt":"未签到","formId":1.5}),
    ] {
        assert!(Transition::from_record(&record).is_err());
    }
    let mut input = json!({"data":{"columnList":[
        {"prop":"qsqddd","value":"sensitive-building"},{"prop":"qdbj","value":"sensitive-room"},
        {"address":"unused","latitude":" 0 ","longitude":-180,"qdbj":"range"}]}});
    assert!(DormitoryInfo::from_response(&input).is_ok());
    for latitude in [
        json!(true),
        json!("NaN"),
        json!("infinity"),
        json!(-91),
        json!(null),
    ] {
        input["data"]["columnList"][2]["latitude"] = latitude;
        let error = DormitoryInfo::from_response(&input).err().unwrap();
        assert!(!format!("{error:?} {error}").contains("sensitive"));
        assert!(DormitoryInfo::extract_address_for_map_fallback(&input).is_none());
    }
}

#[test]
fn active_leave_wins_over_malformed_records_including_interval_endpoints() {
    let record = json!({"lcztmc":"已同意","kssj":"2001-02-03 08:00","jssj":"2001-02-03 10:00"});
    let rows = LeaveRecords::from_items(&[Value::Null, record]);
    for time in ["2001-02-03T00:00:00Z", "2001-02-03T02:00:00Z"] {
        assert_eq!(
            rows.evaluate(DateTime::parse_from_rfc3339(time).unwrap()),
            VacationStatus::ActiveLeave
        );
    }
    assert_eq!(
        rows.evaluate(DateTime::parse_from_rfc3339("2001-02-03T02:00:01Z").unwrap()),
        VacationStatus::Unknown
    );
    assert!(LeaveRecords::from_response(&json!({"data":{"records":{}}})).is_err());
}

#[test]
fn paginated_leave_retains_intervals_and_malformed_flags_in_either_order() {
    let malformed = json!({"data":{"records":[null]}});
    let active = json!({"data":{"records":[{"lcztmc":"已同意","kssj":"2001-02-03 08:00","jssj":"2001-02-03 10:00"}]}});
    let denied = json!({"data":{"records":[{"lcztmc":"未同意"}]}});
    let active_at = DateTime::parse_from_rfc3339("2001-02-03T01:00:00Z").unwrap();
    let expired_at = DateTime::parse_from_rfc3339("2001-02-04T01:00:00Z").unwrap();
    for pages in [
        [&malformed, &active, &denied],
        [&active, &denied, &malformed],
    ] {
        let mut records = LeaveRecords::default();
        for page in pages {
            records.extend(LeaveRecords::from_response(page).unwrap());
        }
        assert!(records.malformed);
        assert_eq!(records.evaluate(active_at), VacationStatus::ActiveLeave);
        assert_eq!(records.evaluate(expired_at), VacationStatus::Unknown);
    }
}
