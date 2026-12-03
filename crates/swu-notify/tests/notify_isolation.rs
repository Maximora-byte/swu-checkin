use std::{
    env, fs,
    path::Path,
    process::{self, Command, Output},
};
use swu_notify::{NotifyChannel, run_notify_parent, run_notify_send_child};

fn invoke(root: &Path, vars: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env::current_exe().unwrap());
    cmd.arg("parent")
        .env("SWUDK_STATE_DIR", root.join("shared"))
        .env("SWUDK_NOTIFY_STATE_DIR", root.join("private"))
        .env("SWUDK_NOTIFY_CHANNEL", "telegram")
        .env("SWUDK_TELEGRAM_BOT_TOKEN", "123:synthetic-fixture")
        .env("SWUDK_NOTIFY_TARGET", "test")
        .env("SWUDK_NOTIFY_DRY_RUN", "0")
        .env("SWUDK_NOTIFY_SEND_TIMEOUT", "30")
        .env("FIXTURE_SENT", root.join("sent"))
        .env("FIXTURE_CHILD_RESULT", "1")
        .envs(vars.iter().copied());
    cmd.output().unwrap()
}

fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "parent") {
        process::exit(run_notify_parent(&env::current_exe().unwrap()));
    }
    if args.first().is_some_and(|arg| arg == "notify") {
        assert_eq!(&args[..2], &["notify", "--send-child"]);
        let channel = match args[2].as_str() {
            "telegram" => NotifyChannel::Telegram,
            "email" => NotifyChannel::Email,
            _ => panic!("unexpected channel"),
        };
        if env::var("SWUDK_NOTIFY_DRY_RUN").as_deref() == Ok("1") {
            process::exit(run_notify_send_child(channel));
        }
        let body = env::var("SWUDK_TELEGRAM_BODY").unwrap();
        assert!(body.contains("没有读取到今天的任务结果"));
        fs::write(env::var_os("FIXTURE_SENT").unwrap(), "attempt").unwrap();
        process::exit(env::var("FIXTURE_CHILD_RESULT").unwrap().parse().unwrap());
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let dry = invoke(root, &[("SWUDK_NOTIFY_DRY_RUN", "1")]);
    assert_eq!(dry.status.code(), Some(0), "{dry:?}");
    assert!(!root.join("private").exists() && !root.join("sent").exists());
    let invalid = invoke(root, &[("SWUDK_NOTIFY_SEND_TIMEOUT", "1")]);
    assert_eq!(invalid.status.code(), Some(2));
    let failed = invoke(root, &[]);
    assert_eq!(failed.status.code(), Some(1));
    assert!(root.join("sent").exists());
    fs::remove_file(root.join("sent")).unwrap();
    let guarded = invoke(root, &[("FIXTURE_CHILD_RESULT", "0")]);
    assert_eq!(guarded.status.code(), Some(1));
    assert!(
        String::from_utf8(guarded.stderr)
            .unwrap()
            .contains("attempt_exists")
    );
    assert!(!root.join("sent").exists());
    let other = tempfile::tempdir().unwrap();
    let success = invoke(other.path(), &[("FIXTURE_CHILD_RESULT", "0")]);
    assert_eq!(success.status.code(), Some(0), "{success:?}");
    fs::remove_file(other.path().join("sent")).unwrap();
    assert_eq!(invoke(other.path(), &[]).status.code(), Some(0));
    assert!(!other.path().join("sent").exists());
}
