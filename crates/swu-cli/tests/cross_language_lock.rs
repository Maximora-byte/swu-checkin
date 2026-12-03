use std::{path::Path, process::Command};
use swu_platform::lock::RuntimeLock;

fn python() -> Command {
    if let Some(executable) = std::env::var_os("SWU_TEST_PYTHON") {
        Command::new(executable)
    } else {
        let mut command = Command::new("uv");
        command.args(["run", "--locked", "python"]);
        command
    }
}

fn isolated(cmd: &mut Command, lock: &Path) {
    cmd.current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("SWU") {
            cmd.env_remove(key);
        }
    }
    cmd.env("SWUDK_LOCK_FILE", lock)
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .stdin(std::process::Stdio::null());
}

#[test]
fn cli_processes_skip_before_credentials_with_foreign_lock_owner() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("checkin.lock");
    let held = RuntimeLock::acquire(&path).unwrap().unwrap();
    let mut py = python();
    isolated(&mut py, &path);
    let result = py.args(["-c",r#"
import os, pathlib, subprocess, sys
entry = pathlib.Path(sys.executable).with_name("swu-checkin.exe" if os.name == "nt" else "swu-checkin")
sys.exit(subprocess.call([str(entry), "run", "--json"]))
"#]).output().unwrap();
    assert!(result.status.success());
    assert!(result.stdout.is_empty());
    assert_eq!(
        String::from_utf8(result.stderr)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["已有签到任务正在运行，本次跳过。"]
    );
    drop(held);
    let mut py = python();
    isolated(&mut py, &path);
    let result = py
        .args([
            "-c",
            r#"
import os, pathlib, subprocess, sys
from swu_checkin.runtime_lock import RuntimeLock
with RuntimeLock(pathlib.Path(os.environ["SWUDK_LOCK_FILE"])):
    p = subprocess.run([sys.argv[1],"run","--json"], stdin=subprocess.DEVNULL, capture_output=True)
assert p.returncode == 0 and p.stdout == b""
assert p.stderr.decode("utf-8").splitlines() == ["已有签到任务正在运行，本次跳过。"]
"#,
            env!("CARGO_BIN_EXE_swu-checkin"),
        ])
        .output()
        .unwrap();
    assert!(result.status.success(), "foreign-lock CLI contract failed");
}
