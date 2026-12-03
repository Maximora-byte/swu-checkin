use std::fs;
use std::process::Command;

#[cfg(not(feature = "contract-offline"))]
#[test]
fn production_binary_excludes_contract_endpoints_and_switches() {
    let exe = env!("CARGO_BIN_EXE_swu-checkin");
    let data = fs::read(exe).unwrap();
    for needle in ["SWU_CONTRACT_URL", "contract-offline-version"] {
        assert!(!data.windows(needle.len()).any(|p| p == needle.as_bytes()));
    }
    let result = Command::new(exe)
        .arg("--contract-offline-version")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(2));
    assert!(result.stdout.is_empty());
}

#[test]
fn actions_outputs_are_strict_and_appended() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("result");
    let output = dir.path().join("outputs");
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_swu-checkin"))
            .arg("actions-result")
            .args([&input, &output])
            .output()
            .unwrap()
    };
    let json = r#"{"schema_version":1,"mode":"checkin","status":"success","code":1,"message":"签到成功","attempts":1,"duration_ms":4}"#;
    fs::write(&output, "existing=true\n").unwrap();
    for bad in [
        json.replace("checkin", "probe"),
        json.replace(":1,", ":true,"),
        "{".into(),
    ] {
        fs::write(&input, bad).unwrap();
        assert_eq!(run().status.code(), Some(2));
        assert_eq!(fs::read_to_string(&output).unwrap(), "existing=true\n");
    }
    fs::write(&input, json).unwrap();
    assert!(run().status.success());
    assert_eq!(
        fs::read_to_string(&output)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        [
            "existing=true",
            "status_code=1",
            "status_msg=签到成功",
            "status_name=success",
            &format!("full_result={json}")
        ]
    );
}
