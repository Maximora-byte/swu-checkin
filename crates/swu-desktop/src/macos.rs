//! macOS manual desktop adapter; Keychain is accessed only by explicit actions.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use swu_core::client::HttpSwuClient;
use swu_core::login::ReqwestAuthSession;
use swu_core::models::CheckinResult;
use swu_core::qr_login::QrLoginEvent;
use swu_core::service::MemoryTokenStore;
use swu_core::time_utils::{now_shanghai, today_shanghai};
use swu_platform::keychain::{KeychainError, KeychainErrorCode, MacOSKeychain};
use swu_platform::lock::RuntimeLock;

use crate::errors::{DesktopError, DesktopErrorCode};
use crate::operations::{DesktopOperations, OperationError};

pub trait CredentialStore: Send + Sync {
    fn save(&self, username: &str, password: &str) -> Result<(), KeychainError>;
    fn load(&self) -> Result<Option<(String, String)>, KeychainError>;
    fn delete(&self) -> Result<(), KeychainError>;
}

pub struct SystemKeychain {
    inner: MacOSKeychain,
}

impl Default for SystemKeychain {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemKeychain {
    /// Construct without accessing Keychain.
    pub fn new() -> Self {
        Self {
            inner: MacOSKeychain::new(),
        }
    }
}

impl CredentialStore for SystemKeychain {
    fn save(&self, username: &str, password: &str) -> Result<(), KeychainError> {
        self.inner.save(username, password)
    }

    fn load(&self) -> Result<Option<(String, String)>, KeychainError> {
        self.inner.load()
    }

    fn delete(&self) -> Result<(), KeychainError> {
        self.inner.delete()
    }
}

pub const fn map_keychain_error(code: KeychainErrorCode) -> DesktopErrorCode {
    match code {
        KeychainErrorCode::MacosRequired => DesktopErrorCode::MacosRequired,
        KeychainErrorCode::Unavailable => DesktopErrorCode::KeychainUnavailable,
        KeychainErrorCode::Cancelled => DesktopErrorCode::KeychainCancelled,
        KeychainErrorCode::Locked => DesktopErrorCode::KeychainLocked,
        KeychainErrorCode::AccessDenied => DesktopErrorCode::KeychainAccessDenied,
        KeychainErrorCode::InvalidData => DesktopErrorCode::KeychainInvalidData,
        KeychainErrorCode::OperationFailed => DesktopErrorCode::KeychainOperationFailed,
    }
}

pub fn app_root() -> Result<PathBuf, DesktopError> {
    #[cfg(target_os = "macos")]
    {
        std::env::home_dir()
            .filter(|p| p.is_absolute())
            .map(|p| p.join("Library/Application Support/SWUCheckin"))
            .ok_or_else(|| DesktopError::new(DesktopErrorCode::MacosRequired))
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err(DesktopError::new(DesktopErrorCode::MacosRequired))
    }
}

pub struct MacOSBackend {
    operations: DesktopOperations,
    keychain: Arc<dyn CredentialStore>,
    tokens: Arc<MemoryTokenStore>,
}

impl fmt::Debug for MacOSBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MacOSBackend")
            .field("root", &self.operations.root())
            .finish_non_exhaustive()
    }
}

impl MacOSBackend {
    pub fn new() -> Result<Self, DesktopError> {
        let root = app_root()?;
        let mut backend = Self::with_root_and_keychain(root, Arc::new(SystemKeychain::new()));
        backend.operations = backend
            .operations
            .with_captcha_provider(crate::operations::default_desktop_captcha_provider());
        Ok(backend)
    }

    pub fn with_root_and_keychain(
        root: impl Into<PathBuf>,
        keychain: Arc<dyn CredentialStore>,
    ) -> Self {
        let tokens = Arc::new(MemoryTokenStore::default());
        let operations =
            DesktopOperations::new(root).with_token_store(Arc::clone(&tokens) as Arc<_>);
        Self {
            operations,
            keychain,
            tokens,
        }
    }

    pub fn with_operations_transform(
        mut self,
        transform: impl FnOnce(DesktopOperations, Arc<MemoryTokenStore>) -> DesktopOperations,
    ) -> Self {
        let tokens = Arc::clone(&self.tokens);
        self.operations = transform(self.operations, tokens);
        self
    }

    pub fn operations(&self) -> &DesktopOperations {
        &self.operations
    }

    pub fn tokens(&self) -> &Arc<MemoryTokenStore> {
        &self.tokens
    }

    pub fn save_credentials(&self, username: &str, password: &str) -> Result<(), DesktopError> {
        if username.trim().is_empty() || password.is_empty() {
            return Err(DesktopError::new(DesktopErrorCode::CredentialsEmpty));
        }
        self.keychain
            .save(username, password)
            .map_err(|err| DesktopError::new(map_keychain_error(err.code)))?;
        self.tokens.clear();
        Ok(())
    }

    pub fn load_credentials(&self) -> Result<Option<(String, String)>, DesktopError> {
        self.keychain
            .load()
            .map_err(|err| DesktopError::new(map_keychain_error(err.code)))
    }

    pub fn delete_credentials(&self) -> Result<(), DesktopError> {
        self.keychain
            .delete()
            .map_err(|err| DesktopError::new(map_keychain_error(err.code)))?;
        self.tokens.clear();
        Ok(())
    }

    pub fn diagnose(&self, username: &str, password: &str) -> bool {
        self.operations.diagnose(username, password)
    }

    pub fn probe(&self, username: &str, password: &str) -> CheckinResult {
        self.operations.probe(username, password)
    }

    pub fn check_in(
        &self,
        username: &str,
        password: &str,
    ) -> Result<CheckinResult, OperationError> {
        self.operations.check_in(username, password)
    }

    pub fn status_text(&self) -> String {
        self.operations.status_text()
    }

    pub fn has_cached_token(&self, username: &str) -> bool {
        self.operations.has_cached_token(username)
    }

    pub fn clear_cached_token(&self, username: &str) -> Result<(), DesktopError> {
        self.operations.clear_cached_token(username)
    }

    pub fn import_auth_token(&self, username: &str, token: &str) -> Result<(), DesktopError> {
        self.operations.import_auth_token(username, token)
    }

    pub fn import_cas_cookie(&self, username: &str, raw_cookie: &str) -> Result<(), DesktopError> {
        self.operations.import_cas_cookie(username, raw_cookie)
    }

    pub fn run_qr_login(
        &self,
        username: &str,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(QrLoginEvent),
    ) -> Result<(), DesktopError> {
        self.operations.run_qr_login(username, cancel, on_event)
    }

    pub fn run_scheduled(&self) -> i32 {
        // The public desktop parser refuses --scheduled on macOS too.
        1
    }

    pub fn self_test(&self) -> i32 {
        self.self_test_with_ocr_hook(Some(&crate::operations::default_ocr_self_test))
    }

    pub fn self_test_with_ocr_hook(&self, ocr_hook: Option<&dyn Fn() -> Result<(), ()>>) -> i32 {
        if ReqwestAuthSession::new(Duration::from_secs(1)).is_err() {
            return 1;
        }
        if HttpSwuClient::new("synthetic-self-test-token", Duration::from_secs(1)).is_err() {
            return 1;
        }
        if now_shanghai().offset().local_minus_utc() != 8 * 3600 || today_shanghai().is_empty() {
            return 1;
        }
        if let Some(hook) = ocr_hook
            && hook().is_err()
        {
            return 1;
        }
        let Ok(dir) = tempfile::Builder::new()
            .prefix("swu-macos-offline-")
            .tempdir()
        else {
            return 1;
        };
        match RuntimeLock::acquire(dir.path().join("test.lock")) {
            Ok(Some(_guard)) => 0,
            Ok(None) | Err(_) => 1,
        }
    }
}
