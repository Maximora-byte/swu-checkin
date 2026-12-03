#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::{process::ExitCode, rc::Rc};

use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter};
use slint::{ComponentHandle, PlatformError};

slint::slint! { export { SpikeWindow } from "../ui/spike.slint"; }

struct SmokePlatform;

impl Platform for SmokePlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
    }
}

fn smoke_check() -> Result<(), Box<dyn std::error::Error>> {
    slint::platform::set_platform(Box::new(SmokePlatform))?;
    let window = SpikeWindow::new()?;
    window.window().set_size(slint::PhysicalSize::new(560, 470));
    window.show()?;
    let snapshot = window.window().take_snapshot()?;
    if snapshot.width() == 0 || snapshot.height() == 0 {
        return Err("输入页渲染失败".into());
    }
    window.invoke_begin_confirmation();
    if window.get_page() != 1 || window.get_confirmed() {
        return Err("确认页初始状态异常".into());
    }
    window.set_confirmation_text("示例".into());
    window.invoke_finish_confirmation();
    if window.get_page() != 1 {
        return Err("必须勾选确认".into());
    }
    window.invoke_cancel_confirmation();
    if window.get_page() != 0 {
        return Err("取消后未返回输入页".into());
    }
    window.invoke_begin_confirmation();
    window.set_sample_password("仅供测试".into());
    window.set_confirmation_text("示例".into());
    window.set_confirmed(true);
    window.invoke_finish_confirmation();
    if window.get_page() != 2 || !window.get_sample_password().is_empty() {
        return Err("结果页状态异常".into());
    }
    window.invoke_show_about();
    window.window().take_snapshot()?;
    window.invoke_close_about();
    window.hide()?;
    Ok(())
}

fn main() -> ExitCode {
    std::panic::set_hook(Box::new(|_| eprintln!("样机运行失败。")));
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let ok = match args.as_slice() {
        [] => SpikeWindow::new().and_then(|window| window.run()).is_ok(),
        [flag] if flag == "--smoke-check" => smoke_check().is_ok(),
        _ => false,
    };
    if ok {
        ExitCode::SUCCESS
    } else {
        eprintln!("样机未能完成运行。");
        ExitCode::FAILURE
    }
}

#[test]
fn bundled_ui_smoke_check() {
    assert!(smoke_check().is_ok());
}
