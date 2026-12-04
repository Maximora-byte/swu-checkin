//! Local OCR asset resolution and SHA-256 verification.

use std::env;
use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::OcrError;

const MODEL_FILE_NAME: &str = "common_old.onnx";
const CHARSET_FILE_NAME: &str = "charset.json";
const MANIFEST_NAMES: &[&str] = &["ocr-manifest.json", "manifest.json"];
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
pub(crate) const MAX_MODEL_BYTES: u64 = 128 * 1024 * 1024;
pub(crate) const MAX_CHARSET_BYTES: u64 = 4 * 1024 * 1024;

#[cfg(target_os = "windows")]
const ORT_DYLIB_NAME: &str = "onnxruntime.dll";
#[cfg(target_os = "macos")]
const ORT_DYLIB_NAME: &str = "libonnxruntime.dylib";
#[cfg(all(unix, not(target_os = "macos")))]
const ORT_DYLIB_NAME: &str = "libonnxruntime.so";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OcrAssetError;

impl fmt::Display for OcrAssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("本地资源完整性校验失败。")
    }
}
impl std::error::Error for OcrAssetError {}

/// Resolved local paths for ONNX Runtime, model weights, and the CTC character table.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OcrConfig {
    pub ort_dylib_path: Option<PathBuf>,
    pub model_path: PathBuf,
    pub charset_path: PathBuf,
}

/// Resolve OCR model, charset, and optional ONNX Runtime dynamic library paths.
///
/// Directory priority: `SWU_OCR_DIR` -> `<exe_dir>/ocr/` -> `<exe_dir>/../ocr/` -> macOS `<exe_dir>/../Resources/ocr/`.
/// Dynamic library priority: `ORT_DYLIB_PATH` -> `<ocr_dir>/<lib>` -> `<exe_dir>/<lib>` ->
/// `<exe_dir>/../lib/<lib>` -> `<exe_dir>/../Frameworks/<lib>`.
/// If `SWU_OCR_MANIFEST` is set or the OCR directory contains `ocr-manifest.json`/`manifest.json`,
/// referenced SHA-256 digests are verified with [`verify_sha256`].
pub fn resolve_ocr_config() -> Result<OcrConfig, OcrError> {
    let exe_dir = env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let ocr_dir = find_ocr_dir(exe_dir.as_deref())?;
    let model_path = ocr_dir.join(MODEL_FILE_NAME);
    let charset_path = ocr_dir.join(CHARSET_FILE_NAME);
    let ort_dylib_path = find_ort_dylib(&ocr_dir, exe_dir.as_deref());

    let config = OcrConfig {
        ort_dylib_path,
        model_path,
        charset_path,
    };
    verify_config_manifest(&config)?;
    Ok(config)
}

fn trim_os_string(value: OsString) -> Option<OsString> {
    let trimmed = value
        .to_str()
        .map(|s| OsString::from(s.trim()))
        .unwrap_or(value);
    (!trimmed.is_empty()).then_some(trimmed)
}

pub(crate) fn trimmed_env_var(name: &str) -> Option<OsString> {
    trim_os_string(env::var_os(name)?)
}

pub(crate) fn platform_ort_dylib_name() -> &'static str {
    ORT_DYLIB_NAME
}

/// Discover the OCR asset directory using an explicit `SWU_OCR_DIR` override or executable-relative fallbacks.
pub fn find_ocr_dir_with(
    env_dir: Option<OsString>,
    exe_dir: Option<&Path>,
) -> Result<PathBuf, OcrError> {
    if let Some(dir) = env_dir.and_then(trim_os_string) {
        let candidate = PathBuf::from(dir);
        return check_ocr_dir(&candidate).map(|()| candidate);
    }

    let mut candidates = Vec::new();
    if let Some(exe_dir) = exe_dir {
        candidates.push(exe_dir.join("ocr"));
        candidates.push(exe_dir.join("..").join("ocr"));
        #[cfg(target_os = "macos")]
        {
            candidates.push(exe_dir.join("..").join("Resources").join("ocr"));
        }
    }

    for candidate in candidates {
        match check_ocr_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(OcrError::AssetNotFound) => continue,
            Err(err) => return Err(err),
        }
    }
    Err(OcrError::AssetNotFound)
}

fn find_ocr_dir(exe_dir: Option<&Path>) -> Result<PathBuf, OcrError> {
    find_ocr_dir_with(env::var_os("SWU_OCR_DIR"), exe_dir)
}

fn check_ocr_dir(dir: &Path) -> Result<(), OcrError> {
    ensure_regular_asset(&dir.join(MODEL_FILE_NAME))?;
    ensure_regular_asset(&dir.join(CHARSET_FILE_NAME))?;
    Ok(())
}

fn ensure_regular_asset(path: &Path) -> Result<(), OcrError> {
    match open_regular(path) {
        Ok(_) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Err(OcrError::AssetNotFound),
        Err(err) if err.kind() == io::ErrorKind::InvalidData => {
            if fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()) {
                Err(OcrError::AssetNotFound)
            } else {
                Err(OcrError::AssetIntegrity)
            }
        }
        Err(_) => Err(OcrError::AssetIntegrity),
    }
}

fn find_ort_dylib(ocr_dir: &Path, exe_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(explicit) = trimmed_env_var("ORT_DYLIB_PATH") {
        return Some(PathBuf::from(explicit));
    }

    let mut candidates = vec![ocr_dir.join(ORT_DYLIB_NAME)];
    if let Some(exe_dir) = exe_dir {
        candidates.push(exe_dir.join(ORT_DYLIB_NAME));
        candidates.push(exe_dir.join("..").join("lib").join(ORT_DYLIB_NAME));
        candidates.push(exe_dir.join("..").join("Frameworks").join(ORT_DYLIB_NAME));
    }
    candidates.into_iter().find(|path| path.is_file())
}

/// Verify `common_old.onnx`, `charset.json`, and optional ORT library digests against a manifest.
pub fn verify_config_manifest(config: &OcrConfig) -> Result<(), OcrError> {
    let manifest_path = if let Some(explicit) = trimmed_env_var("SWU_OCR_MANIFEST") {
        Some(PathBuf::from(explicit))
    } else if let Some(parent) = config.model_path.parent() {
        MANIFEST_NAMES
            .iter()
            .map(|name| parent.join(name))
            .find(|path| fs::symlink_metadata(path).is_ok())
    } else {
        None
    };

    let Some(manifest_path) = manifest_path else {
        return Ok(());
    };
    let manifest_bytes = read_regular_bytes(&manifest_path, MAX_MANIFEST_BYTES)
        .map_err(|_| OcrError::AssetIntegrity)?;
    let value: Value =
        serde_json::from_slice(&manifest_bytes).map_err(|_| OcrError::AssetIntegrity)?;
    let map = value.as_object().ok_or(OcrError::AssetIntegrity)?;
    verify_manifest_object(map, config)
}

fn verify_manifest_object(map: &Map<String, Value>, config: &OcrConfig) -> Result<(), OcrError> {
    let mut verified_any = false;

    if let Some(libraries_val) = map.get("libraries") {
        let libraries = libraries_val.as_object().ok_or(OcrError::AssetIntegrity)?;
        let target = current_ort_target_key().ok_or(OcrError::AssetIntegrity)?;
        let entry = libraries
            .get(target)
            .and_then(Value::as_object)
            .ok_or(OcrError::AssetIntegrity)?;
        let expected_hex = entry
            .get("sha256")
            .and_then(Value::as_str)
            .ok_or(OcrError::AssetIntegrity)?;
        let dylib_path = config
            .ort_dylib_path
            .as_deref()
            .ok_or(OcrError::AssetIntegrity)?;
        verify_sha256(dylib_path, expected_hex).map_err(|_| OcrError::AssetIntegrity)?;
        verified_any = true;
    }

    let files_map = match map.get("files") {
        Some(val) => Some(val.as_object().ok_or(OcrError::AssetIntegrity)?),
        None => None,
    };

    if let Some(hex) = lookup_digest(map, files_map, &[MODEL_FILE_NAME, "model", "model_sha256"])? {
        verify_sha256(&config.model_path, hex).map_err(|_| OcrError::AssetIntegrity)?;
        verified_any = true;
    }

    if let Some(hex) = lookup_digest(
        map,
        files_map,
        &[CHARSET_FILE_NAME, "charset", "charset_sha256"],
    )? {
        verify_sha256(&config.charset_path, hex).map_err(|_| OcrError::AssetIntegrity)?;
        verified_any = true;
    }

    if let Some(hex) = lookup_digest(map, files_map, &[ORT_DYLIB_NAME, "ort", "ort_sha256"])? {
        let dylib_path = config
            .ort_dylib_path
            .as_deref()
            .ok_or(OcrError::AssetIntegrity)?;
        verify_sha256(dylib_path, hex).map_err(|_| OcrError::AssetIntegrity)?;
        verified_any = true;
    }

    if !verified_any {
        return Err(OcrError::AssetIntegrity);
    }
    Ok(())
}

fn lookup_digest<'a>(
    root: &'a Map<String, Value>,
    files: Option<&'a Map<String, Value>>,
    keys: &[&str],
) -> Result<Option<&'a str>, OcrError> {
    for source in [Some(root), files].into_iter().flatten() {
        for key in keys {
            if let Some(entry) = source.get(*key) {
                let digest = match entry {
                    Value::String(s) => s.as_str(),
                    Value::Object(obj) => obj
                        .get("sha256")
                        .and_then(Value::as_str)
                        .ok_or(OcrError::AssetIntegrity)?,
                    _ => return Err(OcrError::AssetIntegrity),
                };
                return Ok(Some(digest));
            }
        }
    }
    Ok(None)
}

fn current_ort_target_key() -> Option<&'static str> {
    if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some("win-x64")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("linux-x64")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some("linux-arm64")
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("osx-arm64")
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some("osx-x64")
    } else {
        None
    }
}

pub(crate) fn read_regular_bytes(path: &Path, max_bytes: u64) -> Result<Vec<u8>, OcrError> {
    let file = match open_regular(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Err(OcrError::AssetNotFound),
        Err(err) if err.kind() == io::ErrorKind::InvalidData => {
            if fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()) {
                return Err(OcrError::AssetNotFound);
            }
            return Err(OcrError::AssetIntegrity);
        }
        Err(_) => return Err(OcrError::AssetIntegrity),
    };
    let original = stamp(&file).map_err(|_| OcrError::AssetIntegrity)?;
    if original.length > max_bytes {
        return Err(OcrError::AssetIntegrity);
    }
    let mut bytes = Vec::with_capacity(original.length as usize);
    let count = file
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| OcrError::AssetIntegrity)?;
    let current = open_regular(path)
        .and_then(|other| stamp(&other))
        .map_err(|_| OcrError::AssetIntegrity)?;
    if original != current || count as u64 != original.length {
        return Err(OcrError::AssetIntegrity);
    }
    Ok(bytes)
}

/// Hashes the opened regular file and verifies that the path still names the same
/// unchanged file at completion. A later open of the path is a separate operation.
pub fn verify_sha256(path: &Path, expected_hex: &str) -> Result<(), OcrAssetError> {
    if expected_hex.len() != 64 || !expected_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(OcrAssetError);
    }
    let mut file = open_regular(path).map_err(|_| OcrAssetError)?;
    verify_open_file(path, &mut file, expected_hex)
}

fn verify_open_file(path: &Path, file: &mut File, expected_hex: &str) -> Result<(), OcrAssetError> {
    let original = stamp(file).map_err(|_| OcrAssetError)?;
    let mut hash = Sha256::new();
    let mut bounded = file.take(original.length.saturating_add(1));
    let count = io::copy(&mut bounded, &mut hash).map_err(|_| OcrAssetError)?;
    let current = open_regular(path)
        .and_then(|other| stamp(&other))
        .map_err(|_| OcrAssetError)?;
    if original != current
        || count != original.length
        || !format!("{:x}", hash.finalize()).eq_ignore_ascii_case(expected_hex)
    {
        return Err(OcrAssetError);
    }
    Ok(())
}

fn open_regular(path: &Path) -> io::Result<File> {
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
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        };
        options
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(FILE_SHARE_READ);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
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
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    Ok(file)
}

#[derive(PartialEq, Eq)]
struct FileStamp {
    volume: u64,
    index: u64,
    length: u64,
    #[cfg(unix)]
    modified: (i64, i64),
    #[cfg(unix)]
    changed: (i64, i64),
    #[cfg(windows)]
    modified: u64,
}

#[cfg(unix)]
fn stamp(file: &File) -> io::Result<FileStamp> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata()?;
    Ok(FileStamp {
        volume: m.dev(),
        index: m.ino(),
        length: m.len(),
        modified: (m.mtime(), m.mtime_nsec()),
        changed: (m.ctime(), m.ctime_nsec()),
    })
}

#[cfg(windows)]
fn stamp(file: &File) -> io::Result<FileStamp> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the file handle and output buffer are live throughout the call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let combine = |hi: u32, lo: u32| u64::from(hi) << 32 | u64::from(lo);
    Ok(FileStamp {
        volume: info.dwVolumeSerialNumber.into(),
        index: combine(info.nFileIndexHigh, info.nFileIndexLow),
        length: combine(info.nFileSizeHigh, info.nFileSizeLow),
        modified: combine(
            info.ftLastWriteTime.dwHighDateTime,
            info.ftLastWriteTime.dwLowDateTime,
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replacement_with_identical_bytes_cannot_substitute_for_the_open_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("asset");
        let replacement = dir.path().join("replacement");
        std::fs::write(&path, b"").unwrap();
        std::fs::write(&replacement, b"").unwrap();
        let mut file = open_regular(&path).unwrap();
        let renamed = std::fs::rename(replacement, &path);
        let digest = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        #[cfg(windows)]
        {
            assert!(renamed.is_err());
            verify_open_file(&path, &mut file, digest).unwrap();
        }
        #[cfg(unix)]
        {
            renamed.unwrap();
            assert!(verify_open_file(&path, &mut file, digest).is_err());
        }
    }
}
