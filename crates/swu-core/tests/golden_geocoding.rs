use serde_json::{Value, json};
use swu_core::geocoding::{
    BEIBEI_CAMPUS, Coordinates, RONGCHANG_CAMPUS, build_dormitory_queries, select_amap_candidate,
    select_nominatim_candidate, wgs84_to_gcj02,
};

fn near(point: Coordinates, expected: &Value, tolerance: f64) {
    assert!((point.latitude - expected["latitude"].as_f64().unwrap()).abs() < tolerance);
    assert!((point.longitude - expected["longitude"].as_f64().unwrap()).abs() < tolerance);
}

#[test]
fn geocoding_normalization_and_gcj02_match_golden() {
    let cases: Value = serde_json::from_str(include_str!(
        "../../../tests/contract/golden/geocoding_vectors.json"
    ))
    .unwrap();
    for case in cases["queries"].as_array().unwrap() {
        let (queries, campus, tokens) = build_dormitory_queries(case["building"].as_str().unwrap());
        assert_eq!(json!(queries), case["queries"]);
        assert_eq!(campus.name, case["campus"].as_str().unwrap());
        assert_eq!(json!(tokens), case["tokens"]);
    }
    for case in cases["fences"].as_array().unwrap() {
        let campus = match case["campus"].as_str().unwrap() {
            "beibei" => BEIBEI_CAMPUS,
            "rongchang" => RONGCHANG_CAMPUS,
            _ => panic!("unknown campus fixture"),
        };
        assert_eq!(
            campus.contains(
                case["latitude"].as_f64().unwrap(),
                case["longitude"].as_f64().unwrap()
            ),
            case["expected"].as_bool().unwrap()
        );
    }
    for case in cases["wgs84_to_gcj02"].as_array().unwrap() {
        near(
            wgs84_to_gcj02(
                case["latitude"].as_f64().unwrap(),
                case["longitude"].as_f64().unwrap(),
            )
            .unwrap(),
            &case["expected"],
            case["tolerance"].as_f64().unwrap(),
        );
    }
    for case in cases["providers"].as_array().unwrap() {
        let building = case["building"].as_str().unwrap();
        let resolved = match case["provider"].as_str().unwrap() {
            "amap" => select_amap_candidate(building, &case["input"]),
            "nominatim" => select_nominatim_candidate(building, &case["input"]),
            _ => panic!("unknown provider fixture"),
        };
        if case["expected"].is_null() {
            assert!(resolved.is_none());
        } else {
            near(resolved.unwrap(), &case["expected"], 1e-9);
        }
    }
}

#[test]
fn rejects_invalid_coordinates_and_cross_campus_labels() {
    for lat in [91.0, f64::INFINITY, f64::NAN] {
        assert!(wgs84_to_gcj02(lat, 0.0).is_err());
    }
    let row = json!({"category":"building","name":"测试园12舍","display_name":"测试园12舍, 荣昌","lat":29.8,"lon":106.4});
    assert!(select_nominatim_candidate("测试园12舍", &json!([row])).is_none());
    let (queries, _, _) = build_dormitory_queries("重庆市北碚区天生路2号西南大学测试园１２舍");
    assert_eq!(&queries[..2], &["北碚 测试园十二舍", "北碚 测试园12舍"]);
}

#[test]
fn identical_provider_duplicates_preserve_a_single_match() {
    let item = json!({"level":"门牌号","district":"北碚区","formatted_address":"测试园十二舍","location":"106.40,29.8"});
    let duplicated = json!({"status":"1","geocodes":[item, item]});
    let point = select_amap_candidate("测试园12舍", &duplicated).unwrap();
    assert!(BEIBEI_CAMPUS.contains(point.latitude, point.longitude));
    for bad in [Value::Bool(true), json!("NaN"), json!([])] {
        let row = json!({"category":"building","name":"测试园十二舍","lat":bad,"lon":106.40});
        assert!(select_nominatim_candidate("测试园12舍", &json!([row])).is_none());
    }
}

#[test]
fn campus_street_and_repeated_prefix_normalization_matches_and_fails_closed() {
    let expected_tokens = vec!["测试园十二舍".to_owned(), "测试园12舍".to_owned()];
    for building in [
        "重庆市北碚区天生街道西南大学西南大学(北碚校区)测试园12舍",
        "重庆市北碚区天生街道天生路2号西南大学(北碚校区)测试园12舍",
    ] {
        let (queries, campus, tokens) = build_dormitory_queries(building);
        assert_eq!(campus.name, BEIBEI_CAMPUS.name);
        assert_eq!(tokens, expected_tokens);
        assert_eq!(&queries[..2], &["北碚 测试园十二舍", "北碚 测试园12舍"]);
    }

    for building in [
        "重庆市荣昌区昌州街道学院路160号西南大学(荣昌校区)测试园一舍",
        "荣昌校区测试园一舍",
    ] {
        let (queries, campus, tokens) = build_dormitory_queries(building);
        assert_eq!(campus.name, RONGCHANG_CAMPUS.name);
        assert_eq!(
            tokens,
            vec!["测试园一舍".to_owned(), "测试园1舍".to_owned()]
        );
        assert_eq!(&queries[..2], &["荣昌 测试园一舍", "荣昌 测试园1舍"]);
    }

    let (rc_queries, rc_campus, rc_tokens) = build_dormitory_queries("荣昌校区测试园十二舍");
    assert_eq!(rc_campus.name, RONGCHANG_CAMPUS.name);
    assert_eq!(rc_tokens, expected_tokens);
    assert_eq!(
        rc_queries,
        vec![
            "荣昌 测试园十二舍".to_owned(),
            "荣昌 测试园12舍".to_owned(),
            "荣昌校区测试园十二舍".to_owned(),
        ]
    );

    for rejected in [
        "重庆市北碚区未知街道西南大学测试园12舍",
        "重庆市北碚区天生街道西南大学(北碚校区)测试园12舍附近",
    ] {
        let (_, _, tokens) = build_dormitory_queries(rejected);
        assert!(tokens.is_empty());
    }

    let accepted = json!({
        "status": "1",
        "geocodes": [{
            "level": "兴趣点",
            "district": "北碚区",
            "formatted_address": "重庆市北碚区天生街道西南大学测试园十二舍",
            "location": "106.40,29.80"
        }]
    });
    assert!(select_amap_candidate("测试园12舍", &accepted).is_some());

    let rejected_noise = json!({
        "status": "1",
        "geocodes": [{
            "level": "兴趣点",
            "district": "北碚区",
            "formatted_address": "重庆市北碚区天生街道西南大学测试园十二舍北门",
            "location": "106.40,29.80"
        }]
    });
    assert!(select_amap_candidate("测试园12舍", &rejected_noise).is_none());
}
