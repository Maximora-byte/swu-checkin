use std::process::ExitCode;

fn main() -> ExitCode {
    swu_core::install_redacted_panic_hook();
    eprintln!("Rust 入口尚未实现。");
    ExitCode::FAILURE
}
