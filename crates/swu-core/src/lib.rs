//! Shared check-in contracts and application logic.

pub mod des;
pub mod models;
pub mod status;
pub mod time_utils;

/// Keep panic payloads and source locations out of user-visible diagnostics.
pub fn install_redacted_panic_hook() {
    std::panic::set_hook(Box::new(|_| eprintln!("程序发生内部错误。")));
}
