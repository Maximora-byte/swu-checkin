use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use swu_core::status::CheckinStatus;
use swu_platform::lock::RuntimeLock;
use swu_platform::storage::{load_run_status, record_run_status};

fn python(script: &str, path: &Path) -> Command {
    let mut cmd = match std::env::var_os("SWU_TEST_PYTHON") {
        Some(python) => Command::new(python),
        None => {
            let mut cmd = Command::new("uv");
            cmd.args(["run", "--locked", "python"]);
            cmd
        }
    };
    cmd.current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .args(["-c", script])
        .arg(path);
    cmd
}

#[test]
fn python_and_rust_exclude_each_other_and_release() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("checkin.lock");
    let rust_lock = RuntimeLock::acquire(&path).unwrap().unwrap();
    assert_eq!(rust_lock.path(), path);
    let probe = r#"
import sys
from pathlib import Path
from swu_checkin.runtime_lock import RuntimeLock
lock = RuntimeLock(Path(sys.argv[1]))
assert lock.acquire() == (sys.argv[2] == 'free')
lock.release()
"#;
    assert!(python(probe, &path).arg("busy").status().unwrap().success());
    drop(rust_lock);
    let ready = dir.path().join("python-ready");
    let mut holder = python(
        r#"
import sys
from pathlib import Path
from swu_checkin.runtime_lock import RuntimeLock
with RuntimeLock(Path(sys.argv[1])):
    Path(sys.argv[2]).touch()
    sys.stdin.buffer.read(1)
"#,
        &path,
    )
    .arg(&ready)
    .stdin(Stdio::piped())
    .spawn()
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !ready.exists() {
        assert!(
            holder.try_wait().unwrap().is_none(),
            "Python lock holder exited early"
        );
        assert!(Instant::now() < deadline, "Python lock holder timed out");
        sleep(Duration::from_millis(20));
    }
    assert!(RuntimeLock::acquire(&path).unwrap().is_none());
    holder.stdin.take().unwrap().write_all(b"x").unwrap();
    assert!(holder.wait().unwrap().success());
    drop(RuntimeLock::acquire(&path).unwrap().unwrap());
    assert!(python(probe, &path).arg("free").status().unwrap().success());
}

#[test]
fn status_file_round_trips_through_python() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("status.json");
    record_run_status(&path, CheckinStatus::Success).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o640);
    }
    let script = r#"
import sys, json, os
from pathlib import Path
from swu_checkin.storage import load_run_status, record_run_status
from swu_checkin.status import CheckinStatus
path = Path(sys.argv[1])
old = load_run_status(path)
assert old.successful and old.attempts[-1].code == 1
raw = path.read_bytes()
assert raw == (json.dumps(json.loads(raw), ensure_ascii=False, separators=(',', ':')) + os.linesep).encode()
record_run_status(path, CheckinStatus.DATA_ERROR)
"#;
    assert!(python(script, &path).status().unwrap().success());
    let state = load_run_status(&path).unwrap().unwrap();
    assert_eq!(state.attempts.last().unwrap().code, 4);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o640);
    }
}
