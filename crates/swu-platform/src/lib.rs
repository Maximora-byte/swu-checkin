//! Platform-specific storage and operating system integration.

use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlatformError;

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("系统平台安全操作失败。")
    }
}

impl std::error::Error for PlatformError {}

#[cfg(windows)]
pub mod dpapi;
pub mod keychain;
pub mod linux_creds;
pub mod lock;
pub mod paths;
pub mod storage;
pub mod token_store;
