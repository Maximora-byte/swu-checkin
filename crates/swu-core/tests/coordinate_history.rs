use std::fs;
use swu_core::coordinate_history::{
    CoordinateHistoryStore, CoordinateSource, FileCoordinateHistoryStore,
};
use swu_core::geocoding::Coordinates;

const BUILDING: &str = "西南大学测试园1舍";
const POINT: Coordinates = Coordinates {
    latitude: 29.821,
    longitude: 106.425,
};

#[test]
fn matches_exported_history_vectors() {
    let fixtures: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/contract/golden/geocoding_vectors.json"
    ))
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.json");
    let store = FileCoordinateHistoryStore::new(&path);
    for row in fixtures["history"].as_array().unwrap() {
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        serde_json::to_writer(file.as_file_mut(), &row["input"]).unwrap();
        file.persist(&path).unwrap();
        let actual = store
            .load_latest(row["building"].as_str().unwrap())
            .map(|c| serde_json::json!({"latitude":c.latitude,"longitude":c.longitude}));
        assert_eq!(
            actual.as_ref(),
            (!row["expected"].is_null()).then_some(&row["expected"])
        );
    }
}

#[test]
fn reads_legacy_v1_and_writes_canonical_v2_json_bytes() {
    use sha2::{Digest, Sha256};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.json");
    let key = format!("{:x}", Sha256::digest(BUILDING.as_bytes()));
    let legacy_v1 = serde_json::json!({
        "version": 1,
        "entries": [
            {
                "building_key": key,
                "latitude": POINT.latitude,
                "longitude": POINT.longitude,
                "source": "school",
                "recorded_at": "2026-12-04T21:10:00+08:00"
            },
            {
                "building_key": key,
                "latitude": 29.825,
                "longitude": 106.425,
                "source": "map",
                "recorded_at": "2026-12-04T21:11:00+08:00"
            }
        ]
    });
    fs::write(&path, serde_json::to_vec(&legacy_v1).unwrap()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    let store = FileCoordinateHistoryStore::new(&path);
    assert!(store.load_latest(BUILDING) == Some(POINT));

    let new = Coordinates {
        latitude: 29.824,
        longitude: 106.428,
    };
    store.record(BUILDING, new, CoordinateSource::Map).unwrap();
    store
        .record(
            "数字格式测试",
            Coordinates {
                latitude: 0.00001,
                longitude: -0.00000013,
            },
            CoordinateSource::Map,
        )
        .unwrap();

    let raw = fs::read_to_string(&path).unwrap();
    let expected_nl = if cfg!(windows) { "\r\n" } else { "\n" };
    assert!(raw.ends_with(expected_nl));
    let body = raw.trim_end_matches(expected_nl);
    assert!(!body.contains(": ") && !body.contains(", "));
    assert!(body.contains("1e-05"));
    assert!(body.contains("-1.3e-07"));

    let parsed: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(parsed["version"], 2);
    let sources: Vec<&str> = parsed["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["source"].as_str().unwrap())
        .collect();
    assert_eq!(sources, ["school", "map", "map"]);
    assert!(store.load_latest(BUILDING) == Some(new));
}

#[test]
fn migrates_legacy_school_records_and_limits_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.json");
    let store = FileCoordinateHistoryStore::new(&path);
    store
        .record(BUILDING, POINT, CoordinateSource::School)
        .unwrap();
    let mut data: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    data["version"] = 1.into();
    let mut stale = data["entries"][0].clone();
    stale["source"] = "map".into();
    stale["latitude"] = 29.83.into();
    data["entries"].as_array_mut().unwrap().push(stale);
    fs::write(&path, data.to_string()).unwrap();
    assert!(store.load_latest(BUILDING) == Some(POINT));
    assert!(store.load_latest("另一栋楼").is_none());
    store
        .record(BUILDING, POINT, CoordinateSource::Map)
        .unwrap();
    let migrated: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(migrated["version"], 2);
    assert_eq!(migrated["entries"].as_array().unwrap().len(), 2);
    for _ in 0..32 {
        store
            .record(BUILDING, POINT, CoordinateSource::Map)
            .unwrap();
    }
    let contents = fs::read_to_string(path).unwrap();
    assert!(!contents.contains(BUILDING));
    let capped: serde_json::Value = serde_json::from_str(&contents).unwrap();
    assert_eq!(capped["entries"].as_array().unwrap().len(), 30);
}

#[cfg(unix)]
#[test]
fn open_reader_keeps_its_snapshot_after_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.json");
    let store = FileCoordinateHistoryStore::new(&path);
    store
        .record(BUILDING, POINT, CoordinateSource::School)
        .unwrap();
    let first = fs::File::open(&path).unwrap();
    store
        .record(BUILDING, POINT, CoordinateSource::Map)
        .unwrap();
    let old: serde_json::Value = serde_json::from_reader(first).unwrap();
    let new: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(old["entries"].as_array().unwrap().len(), 1);
    assert_eq!(new["entries"].as_array().unwrap().len(), 2);
    assert_eq!(old["entries"][0], new["entries"][0]);
}

#[cfg(unix)]
#[test]
fn rejects_symlinks_and_broad_permissions() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target");
    let real = FileCoordinateHistoryStore::new(&target);
    real.record(BUILDING, POINT, CoordinateSource::School)
        .unwrap();
    assert_eq!(
        fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let bytes = fs::read(&target).unwrap();
    let link = dir.path().join("link");
    symlink(&target, &link).unwrap();
    let linked = FileCoordinateHistoryStore::new(link);
    assert!(linked.load_latest(BUILDING).is_none());
    assert!(
        linked
            .record(BUILDING, POINT, CoordinateSource::Map)
            .is_err()
    );
    assert_eq!(fs::read(&target).unwrap(), bytes);
    fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(real.load_latest(BUILDING).is_none());
    assert!(real.record(BUILDING, POINT, CoordinateSource::Map).is_err());
    assert_eq!(fs::read(&target).unwrap(), bytes);
}

#[test]
fn externally_serialized_writers_keep_records_without_persistent_sidecars() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.json");
    let store = FileCoordinateHistoryStore::new(&path);
    assert!(store.load_latest(BUILDING).is_none());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    store
        .record(BUILDING, POINT, CoordinateSource::School)
        .unwrap();
    let run_lock = std::sync::Mutex::new(());
    std::thread::scope(|scope| {
        for index in 0..8 {
            let (store, run_lock) = (&store, &run_lock);
            scope.spawn(move || {
                let _run = run_lock.lock().unwrap();
                store
                    .record(&format!("测试{index}舍"), POINT, CoordinateSource::Map)
                    .unwrap();
            });
        }
    });
    for index in 0..8 {
        assert!(store.load_latest(&format!("测试{index}舍")) == Some(POINT));
    }
    let files: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|f| f.unwrap().path())
        .collect();
    assert_eq!(files, vec![path]);
}
