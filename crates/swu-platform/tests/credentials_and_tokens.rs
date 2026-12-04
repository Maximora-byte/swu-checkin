use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use swu_core::service::{TokenStore, TokenStoreError};
use swu_platform::keychain::{
    ACCOUNT, KeychainBinding, KeychainError, KeychainErrorCode, MacOSKeychain, SERVICE,
};
use swu_platform::linux_creds::{format_credentials_env, quote_environment_value};
use swu_platform::token_store::FileTokenStore;

fn protect_for_platform(raw: &[u8]) -> Vec<u8> {
    #[cfg(windows)]
    {
        swu_platform::dpapi::dpapi_protect(raw).unwrap()
    }
    #[cfg(not(windows))]
    {
        raw.to_vec()
    }
}

fn unprotect_for_platform(raw: &[u8]) -> Vec<u8> {
    #[cfg(windows)]
    {
        swu_platform::dpapi::dpapi_unprotect(raw).unwrap()
    }
    #[cfg(not(windows))]
    {
        raw.to_vec()
    }
}

#[cfg(windows)]
#[test]
fn dpapi_roundtrip_and_fail_closed_without_plaintext_leak() {
    use swu_platform::dpapi::{dpapi_protect, dpapi_unprotect};

    let payload = "secret-dpapi-payload-中文".as_bytes();
    let cipher_a = dpapi_protect(payload).unwrap();
    let cipher_b = dpapi_protect(payload).unwrap();
    assert_ne!(cipher_a, payload);
    assert_ne!(cipher_a, cipher_b);
    assert_eq!(dpapi_unprotect(&cipher_a).unwrap(), payload);
    assert_eq!(dpapi_unprotect(&cipher_b).unwrap(), payload);

    let err = dpapi_unprotect(b"not-valid-dpapi-blob").unwrap_err();
    assert!(!format!("{err} {err:?}").contains("not-valid-dpapi-blob"));
}

#[test]
fn file_token_store_canonical_schema_and_golden_compat() {
    let dir = tempfile::tempdir().unwrap();
    let cache_path = dir.path().join("auth-token-cache");
    let store = FileTokenStore::new(&cache_path);

    // 1. Frozen Python v2.4.1 schema fixture loads cleanly in Rust.
    let legacy_key = format!("{:x}", Sha256::digest(b"20260000001"));
    let legacy_json = json!({
        "version": 1,
        "username_key": legacy_key,
        "token": "legacy-bearer-token",
        "student_id": "20260000001",
    });
    std::fs::write(
        &cache_path,
        protect_for_platform(&serde_json::to_vec(&legacy_json).unwrap()),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&cache_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let loaded = store.get("20260000001").unwrap().unwrap();
    assert_eq!(loaded.token, "legacy-bearer-token");
    assert_eq!(loaded.student_id, "20260000001");
    assert!(store.get("20260000000").unwrap().is_none());

    // 2. Rust save produces exact canonical schema, 0600 mode on Unix, and round-trips cleanly.
    store
        .save("20260000000", "rust-bearer-token", "20260000000")
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&cache_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let raw = unprotect_for_platform(&std::fs::read(&cache_path).unwrap());
    let parsed: Value = serde_json::from_slice(&raw).unwrap();
    let keys: BTreeSet<&str> = parsed
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        BTreeSet::from(["version", "username_key", "token", "student_id"])
    );
    assert_eq!(parsed["version"], 1);
    assert_eq!(
        parsed["username_key"],
        format!("{:x}", Sha256::digest(b"20260000000"))
    );
    assert_eq!(parsed["token"], "rust-bearer-token");
    assert_eq!(parsed["student_id"], "20260000000");

    let reloaded = store.get("20260000000").unwrap().unwrap();
    assert_eq!(reloaded.token, "rust-bearer-token");
    assert_eq!(reloaded.student_id, "20260000000");

    // 3. Delete ignores non-matching user and removes matching user.
    store.delete("other-user").unwrap();
    assert!(cache_path.exists());
    store.delete("20260000000").unwrap();
    assert!(!cache_path.exists());
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "disposable macOS CI runner only"]
fn macos_keychain_ci_smoke() {
    swu_platform::keychain::run_ci_keychain_smoke().unwrap();
}

#[test]
fn token_store_rejects_malformed_schema_and_insecure_files() {
    let dir = tempfile::tempdir().unwrap();
    let cache_path = dir.path().join("auth-token-cache");
    let store = FileTokenStore::new(&cache_path);

    // Non-existent file -> Ok(None)
    assert!(store.get("20260000000").unwrap().is_none());

    // Malformed bytes -> Err(TokenStoreError)
    std::fs::write(&cache_path, b"corrupt-sentinel-value").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&cache_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let err = store.get("20260000000").unwrap_err();
    assert_eq!(err, TokenStoreError);
    assert!(!format!("{err} {err:?}").contains("corrupt-sentinel-value"));

    // Broad permissions & symlink checks on Unix
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        store.save("20260000000", "tok", "20260000000").unwrap();
        std::fs::set_permissions(&cache_path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(store.get("20260000000").unwrap_err(), TokenStoreError);

        let target = dir.path().join("real-target");
        std::fs::write(&target, b"{}").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
        let link = dir.path().join("link-cache");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(
            FileTokenStore::new(&link).get("20260000000").unwrap_err(),
            TokenStoreError
        );
    }

    // Empty inputs rejected
    assert_eq!(store.save("", "tok", "id").unwrap_err(), TokenStoreError);
    assert_eq!(store.save("user", "", "id").unwrap_err(), TokenStoreError);
    assert_eq!(store.save("user", "tok", "").unwrap_err(), TokenStoreError);
}

#[derive(Default)]
struct MockKeychainState {
    calls: Vec<&'static str>,
    stored: Option<Vec<u8>>,
    next_add_status: i32,
    next_update_status: i32,
    next_copy_status: Option<i32>,
    next_delete_status: i32,
}

struct MockKeychainBinding(Arc<Mutex<MockKeychainState>>);

impl KeychainBinding for MockKeychainBinding {
    fn add(&self, service: &str, account: &str, data: &[u8]) -> i32 {
        assert_eq!(service, SERVICE);
        assert_eq!(account, ACCOUNT);
        let mut st = self.0.lock().unwrap();
        st.calls.push("add");
        if st.next_add_status == 0 {
            st.stored = Some(data.to_vec());
        }
        st.next_add_status
    }

    fn update(&self, service: &str, account: &str, data: &[u8]) -> i32 {
        assert_eq!(service, SERVICE);
        assert_eq!(account, ACCOUNT);
        let mut st = self.0.lock().unwrap();
        st.calls.push("update");
        if st.next_update_status == 0 {
            st.stored = Some(data.to_vec());
        }
        st.next_update_status
    }

    fn copy(&self, service: &str, account: &str) -> (i32, Option<Vec<u8>>) {
        assert_eq!(service, SERVICE);
        assert_eq!(account, ACCOUNT);
        let mut st = self.0.lock().unwrap();
        st.calls.push("copy");
        if let Some(status) = st.next_copy_status {
            return (status, None);
        }
        match &st.stored {
            Some(bytes) => (0, Some(bytes.clone())),
            None => (-25300, None),
        }
    }

    fn delete(&self, service: &str, account: &str) -> i32 {
        assert_eq!(service, SERVICE);
        assert_eq!(account, ACCOUNT);
        let mut st = self.0.lock().unwrap();
        st.calls.push("delete");
        if st.next_delete_status == 0 {
            st.stored = None;
        }
        st.next_delete_status
    }
}

#[test]
fn macos_keychain_preserves_acl_on_duplicate_and_maps_closed_error_codes() {
    let state = Arc::new(Mutex::new(MockKeychainState::default()));
    let kc = MacOSKeychain::with_binding(Box::new(MockKeychainBinding(Arc::clone(&state))));

    // Not found -> Ok(None)
    assert_eq!(kc.load().unwrap(), None);

    // Save -> add
    kc.save(" 20260000000 ", "pass-secret").unwrap();
    assert_eq!(
        kc.load().unwrap(),
        Some(("20260000000".into(), "pass-secret".into()))
    );

    // Duplicate item -> update (NEVER delete!)
    state.lock().unwrap().next_add_status = -25299;
    kc.save("20260000000", "new-secret").unwrap();
    let calls = state.lock().unwrap().calls.clone();
    assert!(!calls.contains(&"delete"));
    assert!(calls.ends_with(&["add", "update"]));
    assert_eq!(
        kc.load().unwrap(),
        Some(("20260000000".into(), "new-secret".into()))
    );

    // Error status code mapping
    for (status, expected) in [
        (-128, KeychainErrorCode::Cancelled),
        (-25291, KeychainErrorCode::Unavailable),
        (-25294, KeychainErrorCode::Unavailable),
        (-25295, KeychainErrorCode::Unavailable),
        (-25307, KeychainErrorCode::Unavailable),
        (-25308, KeychainErrorCode::Locked),
        (-25315, KeychainErrorCode::Locked),
        (-25292, KeychainErrorCode::AccessDenied),
        (-25293, KeychainErrorCode::AccessDenied),
        (-34018, KeychainErrorCode::AccessDenied),
        (-26275, KeychainErrorCode::InvalidData),
        (-99999, KeychainErrorCode::OperationFailed),
    ] {
        state.lock().unwrap().next_copy_status = Some(status);
        assert_eq!(kc.load().unwrap_err(), KeychainError::new(expected));
    }

    // Reject malformed payloads & duplicate JSON keys
    state.lock().unwrap().next_copy_status = None;
    for bad in [
        br#"{"schema_version":2,"username":"u","password":"p"}"#.as_slice(),
        br#"{"schema_version":1,"username":" u ","password":"p"}"#.as_slice(),
        br#"{"schema_version":1,"username":"u","password":"p","extra":1}"#.as_slice(),
        br#"{"schema_version":1,"username":"u","username":"u2","password":"p"}"#.as_slice(),
    ] {
        state.lock().unwrap().stored = Some(bad.to_vec());
        assert_eq!(
            kc.load().unwrap_err(),
            KeychainError::new(KeychainErrorCode::InvalidData)
        );
    }

    // Delete is idempotent on errSecItemNotFound
    state.lock().unwrap().next_delete_status = -25300;
    kc.delete().unwrap();

    // Default constructor on non-macOS does not panic on construction and fails with MacosRequired on use
    #[cfg(not(target_os = "macos"))]
    {
        let native = MacOSKeychain::new();
        assert_eq!(
            native.load().unwrap_err(),
            KeychainError::new(KeychainErrorCode::MacosRequired)
        );
    }
}

#[test]
fn linux_credentials_env_quotes_safely_and_rejects_control_chars() {
    assert_eq!(quote_environment_value(r#"a\b"c"#).unwrap(), r#""a\\b\"c""#);
    for bad in ["a\nb", "a\rb", "a\0b"] {
        assert!(quote_environment_value(bad).is_err());
    }
    let env_text = format_credentials_env("20260000000", r#"p"a\ss"#).unwrap();
    assert_eq!(
        env_text,
        "SWUDK_USERNAME=\"20260000000\"\nSWUDK_PASSWORD=\"p\\\"a\\\\ss\"\n"
    );
    assert!(format_credentials_env("   ", "pass").is_err());
    assert!(format_credentials_env("user", "").is_err());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        use swu_platform::linux_creds::write_linux_credentials_env;

        let dir = tempfile::tempdir().unwrap();
        let cred_dir = dir.path().join("etc-swu");
        let cred_file = cred_dir.join("credentials.env");
        write_linux_credentials_env(&cred_file, "20260000000", "secret-pass").unwrap();
        assert_eq!(
            std::fs::metadata(&cred_dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(&cred_file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::read_to_string(&cred_file).unwrap(),
            "SWUDK_USERNAME=\"20260000000\"\nSWUDK_PASSWORD=\"secret-pass\"\n"
        );
    }
}
