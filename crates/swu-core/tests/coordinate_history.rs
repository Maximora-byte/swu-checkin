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
fn python_rust_read_and_write_the_same_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.json");
    let python = |script: &str| {
        let mut command = if let Some(executable) = std::env::var_os("SWU_TEST_PYTHON") {
            std::process::Command::new(executable)
        } else {
            let mut uv = std::process::Command::new("uv");
            uv.args(["run", "--locked", "python"]);
            uv
        };
        assert!(
            command
                .args(["-c", script])
                .arg(&path)
                .arg(BUILDING)
                .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
                .env(
                    "PYTHONPATH",
                    concat!(env!("CARGO_MANIFEST_DIR"), "/../../src")
                )
                .status()
                .unwrap()
                .success()
        );
    };
    python(
        r#"
import json, sys
from pathlib import Path
from swu_checkin.coordinate_history import CoordinateHistoryStore, Coordinates
p, building = Path(sys.argv[1]), sys.argv[2]
CoordinateHistoryStore(p).record(building, Coordinates(29.821, 106.425), source="school")
data = json.loads(p.read_bytes())
data["version"] = 1
data["entries"].append(dict(data["entries"][0], source="map", latitude=29.825))
p.write_text(json.dumps(data), encoding="utf-8")
"#,
    );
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
    python(
        r#"
import json, os, sys
from pathlib import Path
from swu_checkin.coordinate_history import CoordinateHistoryStore, Coordinates
p, building = Path(sys.argv[1]), sys.argv[2]
assert CoordinateHistoryStore(p).load_latest(building) == Coordinates(29.824, 106.428)
data = json.loads(p.read_bytes())
assert [e["source"] for e in data["entries"]] == ["school","map","map"]
assert data["version"] == 2
assert p.read_bytes() == (json.dumps(data,ensure_ascii=False,separators=(",",":"))+os.linesep).encode()
CoordinateHistoryStore(p).record(building, Coordinates(29.826,106.427),source="school")
"#,
    );
    assert!(
        store.load_latest(BUILDING)
            == Some(Coordinates {
                latitude: 29.826,
                longitude: 106.427
            })
    );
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
