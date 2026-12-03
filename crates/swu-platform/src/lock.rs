use std::fmt;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub struct RuntimeLockError;

impl fmt::Display for RuntimeLockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("无法安全获取签到运行锁，本次未执行。")
    }
}

impl std::error::Error for RuntimeLockError {}

pub struct RuntimeLock {
    file: File,
    path: PathBuf,
}

impl fmt::Debug for RuntimeLock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeLock").finish_non_exhaustive()
    }
}

impl RuntimeLock {
    /// Returns None immediately if another process owns the same lock.
    pub fn acquire(path: impl AsRef<Path>) -> Result<Option<Self>, RuntimeLockError> {
        let path = path.as_ref();
        if !path.is_absolute() {
            return Err(RuntimeLockError);
        }
        let mut parents = DirBuilder::new();
        parents.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            parents.mode(0o700);
        }
        parents
            .create(path.parent().ok_or(RuntimeLockError)?)
            .map_err(|_| RuntimeLockError)?;
        let file = platform::open_and_validate(path).map_err(|_| RuntimeLockError)?;
        if platform::acquire(&file).map_err(|_| RuntimeLockError)? {
            Ok(Some(Self {
                file,
                path: path.to_owned(),
            }))
        } else {
            Ok(None)
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for RuntimeLock {
    fn drop(&mut self) {
        platform::release(&self.file);
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    pub(super) fn open_and_validate(path: &Path) -> io::Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o660)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        let opened = file.metadata()?;
        let named = std::fs::symlink_metadata(path)?;
        if !opened.is_file()
            || !named.is_file()
            || (opened.dev(), opened.ino()) != (named.dev(), named.ino())
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(file)
    }

    pub(super) fn acquire(file: &File) -> io::Result<bool> {
        loop {
            // SAFETY: flock borrows a live descriptor and does not transfer ownership.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Ok(true);
            }
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if err.kind() == io::ErrorKind::WouldBlock || err.raw_os_error() == Some(libc::EACCES) {
                return Ok(false);
            }
            return Err(err);
        }
    }

    pub(super) fn release(file: &File) {
        // SAFETY: the descriptor remains open through Drop; closing it also releases the lock.
        unsafe {
            libc::flock(file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::fs::{FileExt, MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::ERROR_LOCK_VIOLATION;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle, LOCKFILE_EXCLUSIVE_LOCK,
        LOCKFILE_FAIL_IMMEDIATELY, LockFileEx, UnlockFileEx,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;

    fn identity(file: &File) -> io::Result<(u32, u32, u32)> {
        let mut id = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: this live handle is borrowed, and id is writable for the duration of the call.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut id) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((id.dwVolumeSerialNumber, id.nFileIndexHigh, id.nFileIndexLow))
    }

    pub(super) fn open_and_validate(path: &Path) -> io::Result<File> {
        let mut options = OpenOptions::new();
        options
            .read(true)
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        let file = options.create(true).truncate(false).open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let named = options.create(false).open(path)?;
        if identity(&file)? != identity(&named)? {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(file)
    }

    fn contention(error: io::Error) -> io::Result<bool> {
        if error.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) {
            Ok(false)
        } else {
            Err(error)
        }
    }

    pub(super) fn acquire(file: &File) -> io::Result<bool> {
        if file.metadata()?.len() == 0 {
            // Python's msvcrt.locking first materializes the byte it locks. Two first-time
            // openers can race here; a locked write means the peer already won.
            match file.seek_write(&[0], 0) {
                Ok(1) => {}
                Ok(_) => return Err(io::ErrorKind::WriteZero.into()),
                Err(e) => return contention(e),
            }
        }
        let mut offset = OVERLAPPED::default();
        // SAFETY: the handle is synchronous and offset describes byte zero for this call.
        if unsafe {
            LockFileEx(
                file.as_raw_handle(),
                LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                0,
                1,
                0,
                &mut offset,
            )
        } == 0
        {
            contention(io::Error::last_os_error())
        } else {
            Ok(true)
        }
    }

    pub(super) fn release(file: &File) {
        let mut offset = OVERLAPPED::default();
        // SAFETY: this guard owns the byte-zero lock and its handle is still live.
        unsafe {
            UnlockFileEx(file.as_raw_handle(), 0, 1, 0, &mut offset);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contention_release_and_file_contents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("lock");
        let first = RuntimeLock::acquire(&path).unwrap().unwrap();
        assert!(RuntimeLock::acquire(&path).unwrap().is_none());
        drop(first);
        assert!(RuntimeLock::acquire(&path).unwrap().is_some());
        assert_eq!(
            std::fs::read(&path).unwrap(),
            if cfg!(windows) { &b"\0"[..] } else { &b""[..] }
        );
    }

    #[test]
    fn unsafe_paths_have_fixed_errors() {
        let err = RuntimeLock::acquire("private-fixture").err().unwrap();
        assert_eq!(err.to_string(), "无法安全获取签到运行锁，本次未执行。");
        assert!(!format!("{err:?}").contains("private-fixture"));
        let dir = tempfile::tempdir().unwrap();
        assert!(RuntimeLock::acquire(dir.path()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinks_without_writing_the_target() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        let link = dir.path().join("link");
        std::fs::write(&target, b"original").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(RuntimeLock::acquire(link).is_err());
        assert_eq!(std::fs::read(target).unwrap(), b"original");
    }
}
