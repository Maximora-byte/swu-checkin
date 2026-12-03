//! Secure per-user authentication token cache compatible with Python `token_store.py`.

use std::collections::BTreeMap;
use std::env;
use std::fmt;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use swu_core::service::{CachedToken, TokenStore, TokenStoreError};

const CACHE_VERSION: u64 = 1;
const MAX_CACHE_BYTES: u64 = 65_536;

fn expand_tilde(path: &Path) -> PathBuf {
    if let Ok(rest) = path.strip_prefix("~")
        && let Some(home) = env::home_dir()
    {
        return home.join(rest);
    }
    path.to_path_buf()
}

/// Resolve the default per-user `auth-token-cache` path matching Python `_default_cache_path`.
pub fn default_token_cache_path() -> Result<PathBuf, TokenStoreError> {
    if let Some(status_file) = env::var_os("SWUDK_STATUS_FILE").filter(|v| !v.is_empty()) {
        let expanded = expand_tilde(Path::new(&status_file));
        let parent = expanded.parent().unwrap_or(Path::new("."));
        return Ok(parent.join("auth-token-cache"));
    }
    #[cfg(windows)]
    {
        let local_app_data = env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .ok_or(TokenStoreError)?;
        Ok(PathBuf::from(local_app_data)
            .join("SWUCheckin")
            .join("auth-token-cache"))
    }
    #[cfg(not(windows))]
    {
        let root = match env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
            Some(dir) => expand_tilde(Path::new(&dir)),
            None => env::home_dir().ok_or(TokenStoreError)?.join(".cache"),
        };
        Ok(root.join("swu-checkin").join("auth-token-cache"))
    }
}

fn username_key(username: &str) -> Result<String, TokenStoreError> {
    if username.is_empty() {
        return Err(TokenStoreError);
    }
    Ok(format!("{:x}", Sha256::digest(username.as_bytes())))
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

#[derive(Serialize)]
struct TokenCachePayload<'a> {
    version: u64,
    username_key: &'a str,
    token: &'a str,
    student_id: &'a str,
}

fn open_private_read(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_TYPE_DISK, GetFileType,
        };
        // SAFETY: GetFileType borrows the live file handle.
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    Ok(file)
}

fn protect_bytes(plain: &[u8]) -> Result<Vec<u8>, TokenStoreError> {
    #[cfg(windows)]
    {
        crate::dpapi::dpapi_protect(plain).map_err(|_| TokenStoreError)
    }
    #[cfg(not(windows))]
    {
        Ok(plain.to_vec())
    }
}

fn unprotect_bytes(protected: &[u8]) -> Result<Vec<u8>, TokenStoreError> {
    #[cfg(windows)]
    {
        crate::dpapi::dpapi_unprotect(protected).map_err(|_| TokenStoreError)
    }
    #[cfg(not(windows))]
    {
        Ok(protected.to_vec())
    }
}

/// Atomic per-user token cache with POSIX `0600` permissions or Windows DPAPI `0x1` protection.
pub struct FileTokenStore {
    path: PathBuf,
}

impl fmt::Debug for FileTokenStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileTokenStore").finish_non_exhaustive()
    }
}

impl FileTokenStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn default_location() -> Result<Self, TokenStoreError> {
        Ok(Self::new(default_token_cache_path()?))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read_record(&self) -> Result<Option<(String, CachedToken)>, TokenStoreError> {
        let file = match open_private_read(&self.path) {
            Ok(f) => f,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(TokenStoreError),
        };
        let mut raw = Vec::new();
        file.take(MAX_CACHE_BYTES + 1)
            .read_to_end(&mut raw)
            .map_err(|_| TokenStoreError)?;
        if raw.len() as u64 > MAX_CACHE_BYTES {
            return Err(TokenStoreError);
        }
        let plain = unprotect_bytes(&raw)?;
        let UniqueJsonObject(map) = serde_json::from_slice(&plain).map_err(|_| TokenStoreError)?;
        if map.len() != 4
            || !map.contains_key("version")
            || !map.contains_key("username_key")
            || !map.contains_key("token")
            || !map.contains_key("student_id")
        {
            return Err(TokenStoreError);
        }
        if map["version"].as_u64() != Some(CACHE_VERSION) {
            return Err(TokenStoreError);
        }
        let stored_key = map["username_key"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(TokenStoreError)?;
        let token = map["token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(TokenStoreError)?;
        let student_id = map["student_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(TokenStoreError)?;
        Ok(Some((
            stored_key.to_owned(),
            CachedToken {
                token: token.to_owned(),
                student_id: student_id.to_owned(),
            },
        )))
    }

    fn write_record(&self, key: &str, record: &CachedToken) -> Result<(), TokenStoreError> {
        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut dirs = DirBuilder::new();
        dirs.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dirs.mode(0o700);
        }
        dirs.create(parent).map_err(|_| TokenStoreError)?;

        let json_bytes = serde_json::to_vec(&TokenCachePayload {
            version: CACHE_VERSION,
            username_key: key,
            token: &record.token,
            student_id: &record.student_id,
        })
        .map_err(|_| TokenStoreError)?;
        let protected = protect_bytes(&json_bytes)?;

        let mut tmp = tempfile::Builder::new()
            .prefix(".auth-token-cache.")
            .tempfile_in(parent)
            .map_err(|_| TokenStoreError)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            tmp.as_file()
                .set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|_| TokenStoreError)?;
        }
        tmp.write_all(&protected).map_err(|_| TokenStoreError)?;
        tmp.as_file().sync_all().map_err(|_| TokenStoreError)?;
        tmp.persist(&self.path).map_err(|_| TokenStoreError)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&self.path, fs::Permissions::from_mode(0o600))
                .map_err(|_| TokenStoreError)?;
        }
        Ok(())
    }
}

impl TokenStore for FileTokenStore {
    fn get(&self, username: &str) -> Result<Option<CachedToken>, TokenStoreError> {
        let expected_key = username_key(username)?;
        let Some((stored_key, cached)) = self.read_record()? else {
            return Ok(None);
        };
        Ok((stored_key == expected_key).then_some(cached))
    }

    fn save(&self, username: &str, token: &str, student_id: &str) -> Result<(), TokenStoreError> {
        if token.is_empty() || student_id.is_empty() {
            return Err(TokenStoreError);
        }
        let key = username_key(username)?;
        self.write_record(
            &key,
            &CachedToken {
                token: token.to_owned(),
                student_id: student_id.to_owned(),
            },
        )
    }

    fn delete(&self, username: &str) -> Result<(), TokenStoreError> {
        let expected_key = username_key(username)?;
        let Some((stored_key, _)) = self.read_record()? else {
            return Ok(());
        };
        if stored_key == expected_key {
            match fs::remove_file(&self.path) {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(_) => return Err(TokenStoreError),
            }
        }
        Ok(())
    }
}
