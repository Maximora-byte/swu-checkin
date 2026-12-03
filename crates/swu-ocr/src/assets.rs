//! SHA-256 verification of an explicitly selected local resource.
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::path::Path;

use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OcrAssetError;

impl fmt::Display for OcrAssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("本地资源完整性校验失败。")
    }
}
impl std::error::Error for OcrAssetError {}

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
