mod admin;
mod args;
mod commands_online;
mod commands_readonly;
#[cfg(feature = "contract-offline")]
mod contract_offline;
mod interactive;
mod offline;

use args::{Channel, Cli, Operation};
use clap::{Parser, error::ErrorKind};
use commands_readonly::ReadOperation;
use std::ffi::OsStr;
use std::path::Path;
use std::process::ExitCode;
use swu_platform::{lock::RuntimeLock, paths::default_lock_path};

fn execute(probe: bool, json: bool) -> i32 {
    #[cfg(feature = "contract-offline")]
    if std::env::var_os("SWU_CONTRACT_URL").is_some() {
        return contract_offline::execute(probe, json);
    }
    if probe {
        commands_readonly::inspect(ReadOperation::Probe { json })
    } else {
        commands_online::run_formal(json)
    }
}

fn formal(json: bool) -> i32 {
    match default_lock_path().and_then(RuntimeLock::acquire) {
        Ok(Some(_guard)) => execute(false, json),
        Ok(None) => {
            eprintln!("已有签到任务正在运行，本次跳过。");
            0
        }
        Err(_) => {
            eprintln!("无法安全获取签到运行锁，本次未执行。");
            1
        }
    }
}

fn notify(child: Option<Channel>) -> i32 {
    use swu_notify::{NotifyChannel, run_notify_parent, run_notify_send_child};
    match child {
        Some(Channel::Email) => run_notify_send_child(NotifyChannel::Email),
        Some(Channel::Telegram) => run_notify_send_child(NotifyChannel::Telegram),
        None => match std::env::current_exe() {
            Ok(exe) => run_notify_parent(&exe),
            Err(_) => {
                eprintln!("notify stage=spawn reason=spawn_error outcome=not_sent");
                1
            }
        },
    }
}

fn run() -> i32 {
    let mut argv: Vec<_> = std::env::args_os().collect();
    let name = argv.first().and_then(|s| Path::new(s).file_name());
    let alias = name == Some(OsStr::new("swu-checkin-notify"))
        || (cfg!(windows)
            && name.is_some_and(|n| n.eq_ignore_ascii_case("swu-checkin-notify.exe")));
    if alias && argv.get(1).map(|s| s.as_os_str()) != Some(OsStr::new("notify")) {
        argv.insert(1, "notify".into());
    }
    let args = match Cli::try_parse_from(argv) {
        Ok(cli) => cli,
        Err(err)
            if matches!(
                err.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) =>
        {
            return if err.print().is_ok() { 0 } else { 1 };
        }
        Err(_) => {
            eprintln!("参数无效，请使用 --help 查看用法。");
            return 2;
        }
    };
    if let Err(message) = args.validate() {
        eprintln!("{message}");
        return 2;
    }
    #[cfg(feature = "contract-offline")]
    if args.contract_offline_version {
        println!("swu-contract-v1");
        return 0;
    }
    let readonly = std::env::var_os("SWUDK_PROBE_ONLY").as_deref() == Some(OsStr::new("1"));
    match args.command {
        Some(Operation::Status { file, .. }) => offline::status(file.as_deref()),
        Some(Operation::ActionsResult {
            result_json,
            github_output,
        }) => offline::actions_result(&result_json, &github_output),
        Some(Operation::Notify { send_child }) => notify(send_child),
        Some(Operation::Run { .. }) if readonly => {
            eprintln!("安全开关 SWUDK_PROBE_ONLY=1 已启用，拒绝执行正式签到。");
            2
        }
        Some(Operation::Run { json, .. }) => formal(json || args.json),
        Some(Operation::Probe { json }) => execute(true, json || args.json),
        None if args.probe || readonly => execute(true, args.json),
        None => formal(args.json),
        Some(Operation::Setup(_)) => commands_readonly::inspect(ReadOperation::Setup),
        Some(Operation::Doctor(_)) => commands_readonly::inspect(ReadOperation::Doctor),
        Some(Operation::ImportToken { stdin, .. }) => commands_readonly::import_token(stdin),
        Some(Operation::QrLogin {
            timeout, invert, ..
        }) => commands_readonly::qr_login(timeout, invert),
        Some(Operation::ImportCookie { stdin, .. }) => commands_readonly::import_cookie(stdin),
        Some(Operation::ClearToken(_)) => commands_readonly::clear_token(),
        Some(Operation::Admin {
            command: args::AdminOperation::SetCredentials { sync_notify },
        }) => admin::set_credentials(sync_notify),
    }
}

fn main() -> ExitCode {
    swu_core::install_redacted_panic_hook();
    ExitCode::from(run() as u8)
}
