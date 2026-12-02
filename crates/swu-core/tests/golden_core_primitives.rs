use serde_json::{Value, json};
use swu_core::des::des_encrypt_pair;
use swu_core::models::{CheckinResult, RunMode};
use swu_core::status::CheckinStatus;
use swu_core::time_utils::{epoch_milliseconds, now_shanghai, parse_swu_datetime, today_shanghai};

#[test]
fn des_matches_all_golden_vectors() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../../../tests/contract/golden/des_vectors.json"
    ))
    .unwrap();
    for c in cases {
        let pair = des_encrypt_pair(
            c["username"].as_str().unwrap(),
            c["password"].as_str().unwrap(),
            c["random"].as_str().unwrap(),
        );
        assert_eq!(
            pair,
            (
                c["expected_u"].as_str().unwrap().to_owned(),
                c["expected_p"].as_str().unwrap().to_owned()
            )
        );
    }
}

#[test]
fn checkin_result_enforces_schema_v1_strictly() {
    let cases: Value = serde_json::from_str(include_str!(
        "../../../tests/contract/golden/notify_cases.json"
    ))
    .unwrap();
    for row in cases["schema_v1"].as_array().unwrap() {
        assert_eq!(
            CheckinResult::from_json_str(&row["input"].to_string()).is_ok(),
            row["accepted"].as_bool().unwrap()
        );
    }
    let model = CheckinResult::from_status(CheckinStatus::Success, 1, 0, RunMode::Checkin).unwrap();
    let reference = &cases["schema_v1"][0]["input"];
    assert_eq!(
        serde_json::from_str::<Value>(&model.to_json_compact()).unwrap(),
        *reference
    );
    for key in reference.as_object().unwrap().keys() {
        let mut missing = reference.clone();
        missing.as_object_mut().unwrap().remove(key);
        assert!(CheckinResult::from_json_str(&missing.to_string()).is_err());
    }
    for field in ["schema_version", "attempts", "duration_ms", "code"] {
        let mut bad = reference.clone();
        bad[field] = json!(true);
        assert!(CheckinResult::from_json_str(&bad.to_string()).is_err());
    }
    assert!(
        CheckinResult::from_status(CheckinStatus::ProbePending, 1, 0, RunMode::Checkin).is_err()
    );
    assert!(CheckinResult::from_status(CheckinStatus::Success, 1, 0, RunMode::Probe).is_err());
}

#[test]
fn shanghai_datetime_parsing_and_offset() {
    let dt = parse_swu_datetime("2026-12-02 21:10").unwrap();
    assert_eq!(dt.to_rfc3339(), "2026-12-02T21:10:00+08:00");
    assert!(parse_swu_datetime("2026-02-30 23:59").is_err());
    let before = now_shanghai();
    let day = today_shanghai();
    let after = now_shanghai();
    assert!(day == before.date_naive().to_string() || day == after.date_naive().to_string());
    assert_eq!(after.offset().local_minus_utc(), 28800);
    assert!(epoch_milliseconds() >= before.timestamp_millis());
}
