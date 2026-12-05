//! Shared check-in contracts and application logic.

pub mod api_models;
pub mod auth;
pub mod client;
pub mod coordinate_history;
pub mod des;
pub mod geocoding;
mod html_dom;
pub mod identity;
pub mod login;
pub mod models;
pub mod oauth_flow;
pub mod qr_login;
#[cfg(feature = "qr-render")]
pub mod qr_render;
pub mod service;
pub mod status;
pub mod time_utils;

/// Keep panic payloads and source locations out of user-visible diagnostics.
pub fn install_redacted_panic_hook() {
    std::panic::set_hook(Box::new(|_| eprintln!("程序发生内部错误。")));
}
