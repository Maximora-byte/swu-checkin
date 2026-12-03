#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    swu_core::install_redacted_panic_hook();
    swu_desktop::cli_entry()
}
