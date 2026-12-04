use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use swu_core::status::CheckinStatus;
use swu_platform::lock::RuntimeLock;
use swu_platform::storage::{load_run_status, record_run_status};

#[test]
fn rust_lock_child_helper() {
    let Some(lock_path) = std::env::var_os("SWU_LOCK_CHILD_PATH") else {
        return;
    };
    let mode = std::env::var("SWU_LOCK_CHILD_MODE").unwrap();
    match mode.as_str() {
        "probe_busy" => {
            assert!(
                RuntimeLock::acquire(Path::new(&lock_path))
                    .unwrap()
                    .is_none()
            );
        }
        "probe_free" => {
            assert!(
                RuntimeLock::acquire(Path::new(&lock_path))
                    .unwrap()
                    .is_some()
            );
        }
        "hold" => {
            let guard = RuntimeLock::acquire(Path::new(&lock_path))
                .unwrap()
                .unwrap();
            let ready = std::env::var_os("SWU_LOCK_CHILD_READY").unwrap();
            fs::write(ready, b"ready").unwrap();
            let mut byte = [0u8; 1];
            let _ = std::io::stdin().read_exact(&mut byte);
            drop(guard);
        }
        other => panic!("unexpected SWU_LOCK_CHILD_MODE: {other}"),
    }
}

fn spawn_lock_child(mode: &str, lock_path: &Path, ready: Option<&Path>) -> Command {
    let exe = std::env::current_exe().unwrap();
    let mut cmd = Command::new(exe);
    cmd.args(["--exact", "rust_lock_child_helper", "--nocapture"])
        .env("SWU_LOCK_CHILD_PATH", lock_path)
        .env("SWU_LOCK_CHILD_MODE", mode);
    if let Some(ready_path) = ready {
        cmd.env("SWU_LOCK_CHILD_READY", ready_path);
    } else {
        cmd.env_remove("SWU_LOCK_CHILD_READY");
    }
    cmd
}

#[test]
fn rust_locks_exclude_across_processes_and_release() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("checkin.lock");

    // 1. Parent holds lock -> child observes busy.
    let rust_lock = RuntimeLock::acquire(&path).unwrap().unwrap();
    assert_eq!(rust_lock.path(), path);
    assert!(
        spawn_lock_child("probe_busy", &path, None)
            .status()
            .unwrap()
            .success()
    );
    drop(rust_lock);

    // 2. Child holds lock -> parent observes busy -> child releases -> parent & next child acquire.
    let ready = dir.path().join("child-ready");
    let mut holder = spawn_lock_child("hold", &path, Some(&ready))
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !ready.exists() {
        assert!(
            holder.try_wait().unwrap().is_none(),
            "Lock holder child exited early"
        );
        assert!(Instant::now() < deadline, "Lock holder child timed out");
        sleep(Duration::from_millis(20));
    }
    assert!(RuntimeLock::acquire(&path).unwrap().is_none());
    holder.stdin.take().unwrap().write_all(b"x").unwrap();
    assert!(holder.wait().unwrap().success());
    drop(RuntimeLock::acquire(&path).unwrap().unwrap());
    assert!(
        spawn_lock_child("probe_free", &path, None)
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn status_file_matches_frozen_python_v2_schema_and_mode() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("status.json");

    // 1. Frozen legacy Python v2 status.json schema loads cleanly.
    let frozen = r#"{"date":"2026-12-04","successful":true,"attempts":[{"at":"2026-12-04T21:10:05+08:00","code":1,"message":"签到成功"}]}"#.to_owned() + "\n";
    fs::write(&path, frozen.as_bytes()).unwrap();
    let legacy = load_run_status(&path).unwrap().unwrap();
    assert!(legacy.successful);
    assert_eq!(legacy.date, "2026-12-04");
    assert_eq!(legacy.attempts.len(), 1);
    assert_eq!(legacy.attempts[0].code, 1);
    fs::remove_file(&path).unwrap();

    // 2. Rust record writes compact JSON + OS newline + Unix 0640 permissions and preserves across updates.
    record_run_status(&path, CheckinStatus::Success).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o640);
    }
    let raw = fs::read_to_string(&path).unwrap();
    let expected_nl = if cfg!(windows) { "\r\n" } else { "\n" };
    assert!(raw.ends_with(expected_nl));
    let trimmed = raw.trim_end_matches(expected_nl);
    assert!(!trimmed.contains(": ") && !trimmed.contains(", "));
    let first = load_run_status(&path).unwrap().unwrap();
    assert!(first.successful);
    assert_eq!(first.attempts.len(), 1);
    assert_eq!(first.attempts[0].code, 1);

    record_run_status(&path, CheckinStatus::DataError).unwrap();
    let state = load_run_status(&path).unwrap().unwrap();
    assert!(state.successful);
    assert_eq!(state.attempts.len(), 2);
    assert_eq!(state.attempts.last().unwrap().code, 4);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o640);
    }
}
