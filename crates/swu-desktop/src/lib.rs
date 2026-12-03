pub mod errors;
pub mod macos;
pub mod operations;
pub mod ui;
pub mod windows;

use std::ffi::OsStr;
use std::process::ExitCode;
use std::sync::Arc;

use crate::macos::MacOSBackend;
use crate::ui::{PlatformCapabilities, run_gui};
use crate::windows::WindowsBackend;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidArgsError;

impl std::fmt::Display for InvalidArgsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("invalid CLI arguments")
    }
}

impl std::error::Error for InvalidArgsError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntryMode {
    Gui,
    Scheduled,
    SelfTest,
    Help,
    Version,
}

pub fn parse_entry_args<I, S>(args: I) -> Result<EntryMode, InvalidArgsError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let items: Vec<_> = args.into_iter().collect();
    match items.as_slice() {
        [] => Ok(EntryMode::Gui),
        [flag] if flag.as_ref() == "--scheduled" => Ok(EntryMode::Scheduled),
        [flag] if flag.as_ref() == "--self-test" => Ok(EntryMode::SelfTest),
        [flag] if flag.as_ref() == "--help" || flag.as_ref() == "-h" => Ok(EntryMode::Help),
        [flag] if flag.as_ref() == "--version" || flag.as_ref() == "-V" => Ok(EntryMode::Version),
        _ => Err(InvalidArgsError),
    }
}

pub fn cli_entry() -> ExitCode {
    let Ok(mode) = parse_entry_args(std::env::args_os().skip(1)) else {
        eprintln!("参数无效，请使用 --help 查看用法。");
        return ExitCode::from(2);
    };

    match mode {
        EntryMode::Help => {
            println!(
                "西南大学寝室签到助手：默认打开桌面窗口\n\n用法：\n  SWUCheckin [选项]\n\n选项：\n  --scheduled   运行已明确启用的计划任务\n  --self-test   仅验证离线依赖，不读取账号或连接学校\n  -h, --help    显示帮助信息\n  -V, --version 显示版本信息"
            );
            ExitCode::SUCCESS
        }
        EntryMode::Version => {
            println!("SWUCheckin {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        EntryMode::SelfTest => {
            let code = if cfg!(target_os = "macos") {
                MacOSBackend::new().map(|b| b.self_test()).unwrap_or(1)
            } else {
                WindowsBackend::new().map(|b| b.self_test()).unwrap_or(1)
            };
            ExitCode::from(code as u8)
        }
        EntryMode::Scheduled => {
            if cfg!(target_os = "macos") {
                return ExitCode::FAILURE;
            }
            let code = WindowsBackend::new()
                .map(|b| b.run_scheduled())
                .unwrap_or(1);
            ExitCode::from(code as u8)
        }
        EntryMode::Gui => {
            let caps = PlatformCapabilities::current();
            let result = if cfg!(target_os = "macos") {
                MacOSBackend::new().map(|b| Arc::new(b) as Arc<dyn crate::ui::DesktopBackendApi>)
            } else {
                WindowsBackend::new().map(|b| Arc::new(b) as Arc<dyn crate::ui::DesktopBackendApi>)
            };
            match result {
                Ok(backend) => {
                    if run_gui(backend, caps).is_ok() {
                        ExitCode::SUCCESS
                    } else {
                        eprintln!("{}", crate::ui::SAFE_ERROR);
                        ExitCode::FAILURE
                    }
                }
                Err(err) => {
                    eprintln!("{err}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}
