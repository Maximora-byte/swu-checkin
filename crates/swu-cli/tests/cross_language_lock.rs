use std::{path::Path, process::Command};
use swu_platform::lock::RuntimeLock;

fn isolated(cmd: &mut Command, lock: &Path) {
    cmd.current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("SWU") {
            cmd.env_remove(key);
        }
    }
    cmd.env("SWUDK_LOCK_FILE", lock)
        .stdin(std::process::Stdio::null());
}

#[test]
fn cli_processes_skip_before_credentials_with_foreign_lock_owner() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("checkin.lock");
    let held = RuntimeLock::acquire(&path).unwrap().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_swu-checkin"));
    isolated(&mut cmd, &path);
    let result = cmd.args(["run", "--json"]).output().unwrap();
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
    assert!(RuntimeLock::acquire(&path).unwrap().is_some());
}
