//! Opt-in macOS credential storage via Security.framework, matching `macos_keychain.py`.
//!
//! Constructing `MacOSKeychain` never accesses Keychain; only explicit user actions
//! call `save`, `load`, or `delete`.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const SERVICE: &str = "io.github.maximora-byte.swu-checkin.desktop-preview";
pub const ACCOUNT: &str = "desktop-credentials-v1";
pub const MAX_VALUE_BYTES: usize = 65_536;

const ERR_SEC_SUCCESS: i32 = 0;
const ERR_SEC_DUPLICATE_ITEM: i32 = -25299;
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeychainErrorCode {
    MacosRequired,
    Unavailable,
    Cancelled,
    Locked,
    AccessDenied,
    InvalidData,
    OperationFailed,
}

impl KeychainErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MacosRequired => "macos_required",
            Self::Unavailable => "unavailable",
            Self::Cancelled => "cancelled",
            Self::Locked => "locked",
            Self::AccessDenied => "access_denied",
            Self::InvalidData => "invalid_data",
            Self::OperationFailed => "operation_failed",
        }
    }
}

/// Only fixed closed codes cross the native boundary; never OS messages or credential values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeychainError {
    pub code: KeychainErrorCode,
}

impl KeychainError {
    pub const fn new(code: KeychainErrorCode) -> Self {
        Self { code }
    }
}

impl fmt::Display for KeychainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code.as_str())
    }
}

impl std::error::Error for KeychainError {}

fn check_status(status: i32) -> Result<(), KeychainError> {
    if status == ERR_SEC_SUCCESS {
        return Ok(());
    }
    let code = match status {
        -128 => KeychainErrorCode::Cancelled, // errSecUserCanceled
        -25291 | -25294 | -25295 | -25307 => KeychainErrorCode::Unavailable,
        -25308 | -25315 => KeychainErrorCode::Locked, // errSecInteractionNotAllowed / Required
        -25292 | -25293 | -34018 => KeychainErrorCode::AccessDenied,
        -26275 => KeychainErrorCode::InvalidData, // errSecDecode
        _ => KeychainErrorCode::OperationFailed,
    };
    Err(KeychainError::new(code))
}

/// Narrow injectable boundary for offline tests and native Security.framework FFI.
pub trait KeychainBinding: Send + Sync {
    fn add(&self, service: &str, account: &str, data: &[u8]) -> i32;
    fn update(&self, service: &str, account: &str, data: &[u8]) -> i32;
    fn copy(&self, service: &str, account: &str) -> (i32, Option<Vec<u8>>);
    fn delete(&self, service: &str, account: &str) -> i32;
}

#[derive(Serialize)]
struct KeychainPayload<'a> {
    schema_version: u64,
    username: &'a str,
    password: &'a str,
}

struct UniqueJsonObject(BTreeMap<String, Value>);

impl<'de> Deserialize<'de> for UniqueJsonObject {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct UniqueMapVisitor;
        impl<'de> Visitor<'de> for UniqueMapVisitor {
            type Value = UniqueJsonObject;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object with unique keys")
            }

            fn visit_map<M>(self, mut access: M) -> Result<Self::Value, M::Error>
            where
                M: MapAccess<'de>,
            {
                let mut map = BTreeMap::new();
                while let Some((k, v)) = access.next_entry::<String, Value>()? {
                    if map.insert(k, v).is_some() {
                        return Err(de::Error::custom("duplicate key"));
                    }
                }
                Ok(UniqueJsonObject(map))
            }
        }
        deserializer.deserialize_map(UniqueMapVisitor)
    }
}

pub struct MacOSKeychain {
    binding: Option<Box<dyn KeychainBinding>>,
}

impl Default for MacOSKeychain {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for MacOSKeychain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MacOSKeychain").finish_non_exhaustive()
    }
}

impl MacOSKeychain {
    /// Construct without accessing Keychain.
    pub fn new() -> Self {
        Self { binding: None }
    }

    pub fn with_binding(binding: Box<dyn KeychainBinding>) -> Self {
        Self {
            binding: Some(binding),
        }
    }

    fn resolve_binding(&self) -> Result<&dyn KeychainBinding, KeychainError> {
        if let Some(binding) = &self.binding {
            return Ok(binding.as_ref());
        }
        #[cfg(target_os = "macos")]
        {
            Ok(&native::NATIVE_BINDING)
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err(KeychainError::new(KeychainErrorCode::MacosRequired))
        }
    }

    pub fn save(&self, username: &str, password: &str) -> Result<(), KeychainError> {
        let trimmed = username.trim();
        if trimmed.is_empty() || password.is_empty() {
            return Err(KeychainError::new(KeychainErrorCode::InvalidData));
        }
        let data = serde_json::to_vec(&KeychainPayload {
            schema_version: 1,
            username: trimmed,
            password,
        })
        .map_err(|_| KeychainError::new(KeychainErrorCode::InvalidData))?;
        if data.len() > MAX_VALUE_BYTES {
            return Err(KeychainError::new(KeychainErrorCode::InvalidData));
        }
        let binding = self.resolve_binding()?;
        let mut status = binding.add(SERVICE, ACCOUNT, &data);
        if status == ERR_SEC_DUPLICATE_ITEM {
            // Never delete-and-readd: preserve existing Keychain item ACL and old value on failure.
            status = binding.update(SERVICE, ACCOUNT, &data);
        }
        check_status(status)
    }

    pub fn load(&self) -> Result<Option<(String, String)>, KeychainError> {
        let binding = self.resolve_binding()?;
        let (status, maybe_data) = binding.copy(SERVICE, ACCOUNT);
        if status == ERR_SEC_ITEM_NOT_FOUND {
            return Ok(None);
        }
        check_status(status)?;
        let Some(data) = maybe_data else {
            return Err(KeychainError::new(KeychainErrorCode::InvalidData));
        };
        if data.is_empty() || data.len() > MAX_VALUE_BYTES {
            return Err(KeychainError::new(KeychainErrorCode::InvalidData));
        }
        let UniqueJsonObject(map) = serde_json::from_slice(&data)
            .map_err(|_| KeychainError::new(KeychainErrorCode::InvalidData))?;
        if map.len() != 3
            || !map.contains_key("schema_version")
            || !map.contains_key("username")
            || !map.contains_key("password")
        {
            return Err(KeychainError::new(KeychainErrorCode::InvalidData));
        }
        if map["schema_version"].as_u64() != Some(1) {
            return Err(KeychainError::new(KeychainErrorCode::InvalidData));
        }
        let username = map["username"]
            .as_str()
            .filter(|s| !s.is_empty() && s.trim() == *s)
            .ok_or_else(|| KeychainError::new(KeychainErrorCode::InvalidData))?;
        let password = map["password"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| KeychainError::new(KeychainErrorCode::InvalidData))?;
        Ok(Some((username.to_owned(), password.to_owned())))
    }

    pub fn delete(&self) -> Result<(), KeychainError> {
        let binding = self.resolve_binding()?;
        let status = binding.delete(SERVICE, ACCOUNT);
        if status == ERR_SEC_ITEM_NOT_FOUND {
            return Ok(());
        }
        check_status(status)
    }
}

#[cfg(target_os = "macos")]
pub fn run_ci_keychain_smoke() -> Result<(), KeychainError> {
    native::run_ci_keychain_smoke()
}

#[cfg(target_os = "macos")]
mod native {
    use super::*;
    use std::ffi::{CString, c_char, c_void};
    use std::ptr;

    type CFTypeRef = *const c_void;
    type CFMutableDictionaryRef = *mut c_void;
    type CFArrayRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFDataRef = *const c_void;
    type OSStatus = i32;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
        static kCFTypeArrayCallBacks: c_void;
        static kCFBooleanTrue: CFTypeRef;

        fn CFStringCreateWithCString(
            alloc: CFTypeRef,
            c_str: *const c_char,
            encoding: u32,
        ) -> CFStringRef;
        fn CFDataCreate(alloc: CFTypeRef, bytes: *const u8, length: isize) -> CFDataRef;
        fn CFArrayCreate(
            alloc: CFTypeRef,
            values: *const CFTypeRef,
            num_values: isize,
            callbacks: *const c_void,
        ) -> CFArrayRef;
        fn CFDictionaryCreateMutable(
            alloc: CFTypeRef,
            capacity: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> CFMutableDictionaryRef;
        fn CFDictionarySetValue(dict: CFMutableDictionaryRef, key: CFTypeRef, value: CFTypeRef);
        fn CFGetTypeID(cf: CFTypeRef) -> usize;
        fn CFDataGetTypeID() -> usize;
        fn CFDataGetLength(data: CFDataRef) -> isize;
        fn CFDataGetBytePtr(data: CFDataRef) -> *const u8;
        fn CFRelease(cf: CFTypeRef);
    }

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        static kSecClass: CFTypeRef;
        static kSecClassGenericPassword: CFTypeRef;
        static kSecAttrService: CFTypeRef;
        static kSecAttrAccount: CFTypeRef;
        static kSecValueData: CFTypeRef;
        static kSecReturnData: CFTypeRef;
        static kSecMatchLimit: CFTypeRef;
        static kSecMatchLimitOne: CFTypeRef;
        static kSecUseKeychain: CFTypeRef;
        static kSecMatchSearchList: CFTypeRef;

        fn SecKeychainCopyDefault(keychain: *mut CFTypeRef) -> OSStatus;
        fn SecKeychainGetUserInteractionAllowed(state: *mut u8) -> OSStatus;
        fn SecKeychainSetUserInteractionAllowed(state: u8) -> OSStatus;
        fn SecItemAdd(attributes: CFTypeRef, result: *mut CFTypeRef) -> OSStatus;
        fn SecItemUpdate(query: CFTypeRef, attributes_to_update: CFTypeRef) -> OSStatus;
        fn SecItemCopyMatching(query: CFTypeRef, result: *mut CFTypeRef) -> OSStatus;
        fn SecItemDelete(query: CFTypeRef) -> OSStatus;
    }

    struct CfScope {
        owned: Vec<CFTypeRef>,
    }

    impl CfScope {
        fn new() -> Self {
            Self { owned: Vec::new() }
        }

        fn own(&mut self, ptr: CFTypeRef) -> Option<CFTypeRef> {
            if ptr.is_null() {
                None
            } else {
                self.owned.push(ptr);
                Some(ptr)
            }
        }

        fn string(&mut self, value: &str) -> Option<CFTypeRef> {
            let c = CString::new(value).ok()?;
            // SAFETY: c is a valid NUL-terminated UTF-8 string.
            let s = unsafe {
                CFStringCreateWithCString(ptr::null(), c.as_ptr(), K_CF_STRING_ENCODING_UTF8)
            };
            self.own(s)
        }

        fn data(&mut self, bytes: &[u8]) -> Option<CFTypeRef> {
            let len = isize::try_from(bytes.len()).ok()?;
            // SAFETY: bytes is valid for len bytes.
            let d = unsafe { CFDataCreate(ptr::null(), bytes.as_ptr(), len) };
            self.own(d)
        }

        fn single_array(&mut self, elem: CFTypeRef) -> Option<CFTypeRef> {
            let values = [elem];
            // SAFETY: values contains one live CFTypeRef and uses Apple's standard array callbacks.
            let arr = unsafe {
                CFArrayCreate(
                    ptr::null(),
                    values.as_ptr(),
                    1,
                    ptr::addr_of!(kCFTypeArrayCallBacks),
                )
            };
            self.own(arr)
        }

        fn dict(&mut self, entries: &[(CFTypeRef, CFTypeRef)]) -> Option<CFMutableDictionaryRef> {
            // SAFETY: standard CoreFoundation mutable dictionary with kCFType callbacks.
            let dict = unsafe {
                CFDictionaryCreateMutable(
                    ptr::null(),
                    0,
                    ptr::addr_of!(kCFTypeDictionaryKeyCallBacks),
                    ptr::addr_of!(kCFTypeDictionaryValueCallBacks),
                )
            };
            if dict.is_null() {
                return None;
            }
            self.owned.push(dict.cast());
            for &(k, v) in entries {
                // SAFETY: dict, k, and v are valid non-null CF objects.
                unsafe { CFDictionarySetValue(dict, k, v) };
            }
            Some(dict)
        }
    }

    impl Drop for CfScope {
        fn drop(&mut self) {
            for ptr in self.owned.drain(..).rev() {
                // SAFETY: every pointer in owned was created/copied with +1 retain count.
                unsafe { CFRelease(ptr) };
            }
        }
    }

    fn base_entries(
        scope: &mut CfScope,
        service: &str,
        account: &str,
        adding: bool,
    ) -> Result<Vec<(CFTypeRef, CFTypeRef)>, OSStatus> {
        let mut kc: CFTypeRef = ptr::null();
        // SAFETY: SecKeychainCopyDefault writes a +1 retained SecKeychainRef on success.
        let status = unsafe { SecKeychainCopyDefault(&mut kc) };
        if !kc.is_null() {
            scope.own(kc);
        }
        if status != ERR_SEC_SUCCESS {
            return Err(status);
        }
        if kc.is_null() {
            return Err(-25291);
        }
        let svc = scope.string(service).ok_or(-25291)?;
        let acct = scope.string(account).ok_or(-25291)?;
        // SAFETY: extern Security.framework CFStringRef constants are immutable globals.
        let mut entries = unsafe {
            vec![
                (kSecClass, kSecClassGenericPassword),
                (kSecAttrService, svc),
                (kSecAttrAccount, acct),
            ]
        };
        if adding {
            // SAFETY: kSecUseKeychain is a Security.framework constant.
            entries.push((unsafe { kSecUseKeychain }, kc));
        } else {
            let list = scope.single_array(kc).ok_or(-25291)?;
            // SAFETY: kSecMatchSearchList is a Security.framework constant.
            entries.push((unsafe { kSecMatchSearchList }, list));
        }
        Ok(entries)
    }

    pub(super) struct NativeSecurityBinding;
    pub(super) static NATIVE_BINDING: NativeSecurityBinding = NativeSecurityBinding;

    impl KeychainBinding for NativeSecurityBinding {
        fn add(&self, service: &str, account: &str, data: &[u8]) -> i32 {
            let mut scope = CfScope::new();
            let mut entries = match base_entries(&mut scope, service, account, true) {
                Ok(e) => e,
                Err(code) => return code,
            };
            let Some(val) = scope.data(data) else {
                return -25291;
            };
            entries.push((unsafe { kSecValueData }, val));
            let Some(dict) = scope.dict(&entries) else {
                return -25291;
            };
            // SAFETY: dict is a valid CFDictionaryRef alive until scope drops.
            unsafe { SecItemAdd(dict.cast(), ptr::null_mut()) }
        }

        fn update(&self, service: &str, account: &str, data: &[u8]) -> i32 {
            let mut scope = CfScope::new();
            let entries = match base_entries(&mut scope, service, account, false) {
                Ok(e) => e,
                Err(code) => return code,
            };
            let Some(val) = scope.data(data) else {
                return -25291;
            };
            let Some(query) = scope.dict(&entries) else {
                return -25291;
            };
            let Some(attrs) = scope.dict(&[(unsafe { kSecValueData }, val)]) else {
                return -25291;
            };
            // SAFETY: query and attrs are valid CFDictionaryRefs alive until scope drops.
            unsafe { SecItemUpdate(query.cast(), attrs.cast()) }
        }

        fn copy(&self, service: &str, account: &str) -> (i32, Option<Vec<u8>>) {
            let mut scope = CfScope::new();
            let mut entries = match base_entries(&mut scope, service, account, false) {
                Ok(e) => e,
                Err(code) => return (code, None),
            };
            unsafe {
                entries.push((kSecReturnData, kCFBooleanTrue));
                entries.push((kSecMatchLimit, kSecMatchLimitOne));
            }
            let Some(query) = scope.dict(&entries) else {
                return (-25291, None);
            };
            let mut result: CFTypeRef = ptr::null();
            // SAFETY: SecItemCopyMatching writes a +1 retained CFDataRef to result on success.
            let status = unsafe { SecItemCopyMatching(query.cast(), &mut result) };
            if !result.is_null() {
                scope.own(result);
            }
            if status != ERR_SEC_SUCCESS {
                return (status, None);
            }
            if result.is_null() {
                return (-26275, None);
            }
            // SAFETY: result is a live CFTypeRef owned by scope.
            unsafe {
                if CFGetTypeID(result) != CFDataGetTypeID() {
                    return (-26275, None);
                }
                let len = CFDataGetLength(result);
                if len <= 0 || len as usize > MAX_VALUE_BYTES {
                    return (-26275, None);
                }
                let ptr = CFDataGetBytePtr(result);
                if ptr.is_null() {
                    return (-26275, None);
                }
                let slice = std::slice::from_raw_parts(ptr, len as usize);
                (status, Some(slice.to_vec()))
            }
        }

        fn delete(&self, service: &str, account: &str) -> i32 {
            let mut scope = CfScope::new();
            let entries = match base_entries(&mut scope, service, account, false) {
                Ok(e) => e,
                Err(code) => return code,
            };
            let Some(query) = scope.dict(&entries) else {
                return -25291;
            };
            // SAFETY: query is a valid CFDictionaryRef alive until scope drops.
            unsafe { SecItemDelete(query.cast()) }
        }
    }

    struct InteractionGuard(u8);

    impl Drop for InteractionGuard {
        fn drop(&mut self) {
            // SAFETY: restores the process-local Keychain UI flag captured on entry.
            unsafe {
                let _ = SecKeychainSetUserInteractionAllowed(self.0);
            }
        }
    }

    struct SmokeBinding {
        service: String,
        account: &'static str,
    }

    impl KeychainBinding for SmokeBinding {
        fn add(&self, _service: &str, _account: &str, data: &[u8]) -> i32 {
            NATIVE_BINDING.add(&self.service, self.account, data)
        }

        fn update(&self, _service: &str, _account: &str, data: &[u8]) -> i32 {
            NATIVE_BINDING.update(&self.service, self.account, data)
        }

        fn copy(&self, _service: &str, _account: &str) -> (i32, Option<Vec<u8>>) {
            NATIVE_BINDING.copy(&self.service, self.account)
        }

        fn delete(&self, _service: &str, _account: &str) -> i32 {
            NATIVE_BINDING.delete(&self.service, self.account)
        }
    }

    struct DeleteGuard<'a>(&'a MacOSKeychain);

    impl Drop for DeleteGuard<'_> {
        fn drop(&mut self) {
            let _ = self.0.delete();
        }
    }

    pub(super) fn run_ci_keychain_smoke() -> Result<(), KeychainError> {
        if std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true")
            || std::env::var("RUNNER_OS").as_deref() != Ok("macOS")
        {
            return Err(KeychainError::new(KeychainErrorCode::Unavailable));
        }
        let mut previous: u8 = 1;
        // SAFETY: process-local flag query and disable; never unlocks or alters Keychain ACLs.
        unsafe {
            check_status(SecKeychainGetUserInteractionAllowed(&mut previous))?;
            check_status(SecKeychainSetUserInteractionAllowed(0))?;
        }
        let _interaction_guard = InteractionGuard(previous);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let service = format!(
            "io.github.maximora-byte.swu-checkin.ci.{nanos}-{}",
            std::process::id()
        );
        let store = MacOSKeychain::with_binding(Box::new(SmokeBinding {
            service,
            account: "synthetic-smoke-only",
        }));
        let _delete_guard = DeleteGuard(&store);
        if store.load()?.is_some() {
            return Err(KeychainError::new(KeychainErrorCode::OperationFailed));
        }
        store.save("synthetic-user-1", "synthetic-secret-1")?;
        if store.load()? != Some(("synthetic-user-1".into(), "synthetic-secret-1".into())) {
            return Err(KeychainError::new(KeychainErrorCode::OperationFailed));
        }
        store.save("synthetic-user-2", "synthetic-secret-2")?;
        if store.load()? != Some(("synthetic-user-2".into(), "synthetic-secret-2".into())) {
            return Err(KeychainError::new(KeychainErrorCode::OperationFailed));
        }
        store.delete()?;
        if store.load()?.is_some() {
            return Err(KeychainError::new(KeychainErrorCode::OperationFailed));
        }
        store.delete()?;
        Ok(())
    }
}
