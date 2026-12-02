//! Shared check-in contracts and application logic.

/// Keep panic payloads and source locations out of user-visible diagnostics.
pub fn install_redacted_panic_hook() {
    std::panic::set_hook(Box::new(|_| eprintln!("程序发生内部错误。")));
}
