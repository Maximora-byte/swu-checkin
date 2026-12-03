//! Private replay guards and bounded reading of producer-owned status reports.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use swu_core::status::CheckinStatus;
use swu_platform::storage::{StoredRunStatus, parse_run_status};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StateError;

fn read_status(path: &Path) -> Option<StoredRunStatus> {
    const LIMIT: u64 = 16_384;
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
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > LIMIT {
        return None;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return None;
        }
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > LIMIT {
        return None;
    }
    parse_run_status(&serde_json::from_slice(&bytes).ok()?).ok()
}

pub(crate) fn status_message(path: &Path, today: &str) -> String {
    let missing = |reason: &str| {
        format!("❌ SWU 宿舍签到未完成\n日期：{today}\n原因：{reason}\n请尽快手动检查。")
    };
    let Some(status) = read_status(path) else {
        return missing("没有读取到今天的任务结果");
    };
    let count = status.attempts.len();
    if status.date != today || count == 0 {
        return missing("今天没有产生有效的任务结果");
    }
    let codes = || {
        status
            .attempts
            .iter()
            .filter_map(|a| CheckinStatus::from_code(a.code))
    };
    if let Some(code) = codes()
        .rev()
        .find(|c| matches!(c, CheckinStatus::Success | CheckinStatus::AlreadyCheckedIn))
    {
        return format!(
            "✅ SWU 宿舍签到成功\n日期：{today}\n结果：{}\n今日执行：{count} 次",
            code.message()
        );
    }
    if codes().any(|c| c == CheckinStatus::OnLeave) {
        return format!(
            "ℹ️ SWU 宿舍签到：今日无需签到\n日期：{today}\n原因：请假期间\n今日执行：{count} 次"
        );
    }
    let code = codes()
        .next_back()
        .expect("status parser guarantees valid attempt codes");
    format!(
        "❌ SWU 宿舍签到未完成\n日期：{today}\n最后结果：{}\n今日执行：{count} 次\n请尽快手动检查。",
        code.message()
    )
}

// Canonicalize existing ancestors, including links, even when the state directory
// itself is missing. Check overlap before creating anything in the producer tree.
fn resolved(path: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let mut result = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::ParentDir => {
                result.pop();
            }
            Component::Normal(name) => {
                result.push(name);
                match fs::canonicalize(&result) {
                    Ok(real) => result = real,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        match fs::symlink_metadata(&result) {
                            // Another starter may have just created this component.
                            // Resolve it now, including any link; dangling links still fail.
                            Ok(_) => result = fs::canonicalize(&result)?,
                            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                            Err(e) => return Err(e),
                        }
                    }
                    Err(e) => return Err(e),
                }
            }
            other => result.push(other.as_os_str()),
        }
    }
    Ok(result)
}

struct PrivateDirectory {
    #[cfg(unix)]
    file: File,
    #[cfg(windows)]
    path: PathBuf,
    #[cfg(windows)]
    _handle: File,
}

impl PrivateDirectory {
    fn open(path: &Path, shared: &Path) -> io::Result<Self> {
        if resolved(path)?.starts_with(resolved(shared)?) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut dirs = fs::DirBuilder::new();
        dirs.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dirs.mode(0o700);
        }
        dirs.create(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
            let real;
            let mut target = path;
            if path == Path::new("/var/lib/swu-checkin-notify")
                && fs::symlink_metadata(path)?.is_symlink()
            {
                let parent = fs::metadata("/var/lib")?;
                real = fs::canonicalize(path)?;
                if parent.uid() != 0
                    || parent.mode() & 0o022 != 0
                    || real != Path::new("/var/lib/private/swu-checkin-notify")
                {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                target = &real;
            }
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(target)?;
            let opened = file.metadata()?;
            let named = fs::symlink_metadata(target)?;
            // SAFETY: geteuid takes no arguments and reads only the current process identity.
            if opened.uid() != unsafe { libc::geteuid() }
                || opened.mode() & 0o077 != 0
                || (opened.dev(), opened.ino()) != (named.dev(), named.ino())
                || resolved(target)?.starts_with(resolved(shared)?)
            {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Ok(Self { file })
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
            let handle = OpenOptions::new()
                .read(true)
                .share_mode(3)
                .custom_flags(0x0200_0000 | 0x0020_0000)
                .open(path)?;
            let metadata = handle.metadata()?;
            if !metadata.is_dir() || metadata.file_attributes() & 0x400 != 0 {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Ok(Self {
                path: fs::canonicalize(path)?,
                _handle: handle,
            })
        }
    }

    fn exists(&self, name: &str) -> io::Result<bool> {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let name = std::ffi::CString::new(name)?;
            let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
            // SAFETY: names are relative basenames; the directory handle and output remain live.
            if unsafe {
                libc::fstatat(
                    self.file.as_raw_fd(),
                    name.as_ptr(),
                    stat.as_mut_ptr(),
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            } == 0
            {
                // SAFETY: successful fstatat initialized all fields.
                if unsafe { stat.assume_init() }.st_mode & libc::S_IFMT != libc::S_IFREG {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                return Ok(true);
            }
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::NotFound {
                Ok(false)
            } else {
                Err(error)
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            match fs::symlink_metadata(self.path.join(name)) {
                Ok(m) if m.is_file() && m.file_attributes() & 0x400 == 0 => Ok(true),
                Ok(_) => Err(io::ErrorKind::InvalidData.into()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
                Err(e) => Err(e),
            }
        }
    }

    fn create(&self, name: &str, content: &[u8]) -> io::Result<bool> {
        #[cfg(unix)]
        let opened = {
            use std::os::fd::{AsRawFd, FromRawFd};
            let name = std::ffi::CString::new(name)?;
            // SAFETY: openat uses a live directory descriptor and NUL-terminated basename.
            let fd = unsafe {
                libc::openat(
                    self.file.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_CLOEXEC
                        | libc::O_NOFOLLOW,
                    0o600 as libc::c_uint,
                )
            };
            if fd < 0 {
                Err(io::Error::last_os_error())
            } else {
                // SAFETY: successful openat returned a newly owned descriptor.
                Ok(unsafe { File::from_raw_fd(fd) })
            }
        };
        #[cfg(windows)]
        let opened = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.path.join(name));
        match opened {
            Ok(mut f) => {
                f.write_all(content)?;
                f.sync_all()?;
                Ok(true)
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(e),
        }
    }
}

pub(crate) struct NotifyState {
    directory: PrivateDirectory,
    attempt: String,
    done: String,
}

impl NotifyState {
    pub(crate) fn prepare(
        private: &Path,
        shared: &Path,
        today: &str,
        email: bool,
    ) -> Result<Self, StateError> {
        if today.len() != 10
            || !today.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 4 | 7) {
                    b == b'-'
                } else {
                    b.is_ascii_digit()
                }
            })
        {
            return Err(StateError);
        }
        let directory = PrivateDirectory::open(private, shared).map_err(|_| StateError)?;
        let sentinel = ".legacy-guards-imported";
        if !directory.exists(sentinel).map_err(|_| StateError)? {
            for suffix in ["", "-email"] {
                for prefix in ["notified", "notify-attempt"] {
                    match fs::symlink_metadata(shared.join(format!("{prefix}-{today}{suffix}"))) {
                        Ok(_) => {
                            directory
                                .create(
                                    &format!("notify-attempt-{today}{suffix}"),
                                    b"delivery_unverified\n",
                                )
                                .map_err(|_| StateError)?;
                        }
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        Err(_) => return Err(StateError),
                    }
                }
            }
            directory
                .create(sentinel, b"done\n")
                .map_err(|_| StateError)?;
        }
        let suffix = if email { "-email" } else { "" };
        Ok(Self {
            directory,
            attempt: format!("notify-attempt-{today}{suffix}"),
            done: format!("notified-{today}{suffix}"),
        })
    }

    pub(crate) fn already_notified(&self) -> Result<bool, StateError> {
        self.directory.exists(&self.done).map_err(|_| StateError)
    }
    pub(crate) fn claim(&self) -> Result<bool, StateError> {
        self.directory
            .create(&self.attempt, b"delivery_unverified\n")
            .map_err(|_| StateError)
    }
    pub(crate) fn mark_notified(&self) -> Result<(), StateError> {
        if self
            .directory
            .create(&self.done, b"sent\n")
            .map_err(|_| StateError)?
        {
            Ok(())
        } else {
            Err(StateError)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const DAY: &str = "2001-02-03";

    #[test]
    fn matches_python_notification_vectors() {
        let data: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tests/contract/golden/notify_cases.json"
        ))
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("status.json");
        for row in data["statuses"].as_array().unwrap() {
            fs::write(&file, serde_json::to_vec(&row["input"]).unwrap()).unwrap();
            assert_eq!(
                status_message(&file, DAY),
                row["expected_message"].as_str().unwrap()
            );
        }
        for row in data["markers"].as_array().unwrap() {
            let root = tempfile::tempdir().unwrap();
            let private = root.path().join("private");
            let shared = root.path().join("shared");
            fs::create_dir(&shared).unwrap();
            fs::write(shared.join(row["legacy"].as_str().unwrap()), "").unwrap();
            NotifyState::prepare(&private, &shared, DAY, false).unwrap();
            for (name, v) in row["expected_private"].as_object().unwrap() {
                assert_eq!(
                    fs::read_to_string(private.join(name)).unwrap(),
                    v.as_str().unwrap()
                );
            }
        }
    }

    #[test]
    fn one_attempt_per_channel_even_with_concurrent_starts() {
        let root = tempfile::tempdir().unwrap();
        let shared = root.path().join("shared");
        let private = root.path().join("private");
        let start = std::sync::Barrier::new(8);
        let claims = std::thread::scope(|s| {
            let tasks: Vec<_> = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        start.wait();
                        NotifyState::prepare(&private, &shared, DAY, false)
                            .unwrap()
                            .claim()
                            .unwrap()
                    })
                })
                .collect();
            tasks
                .into_iter()
                .filter_map(|t| t.join().unwrap().then_some(()))
                .count()
        });
        assert_eq!(claims, 1);
        let email = NotifyState::prepare(&private, &shared, DAY, true).unwrap();
        assert!(email.claim().unwrap());
        assert!(!email.already_notified().unwrap());
        email.mark_notified().unwrap();
        assert!(email.already_notified().unwrap());
        assert!(NotifyState::prepare(&shared.join("private"), &shared, DAY, false).is_err());
        assert!(!shared.exists());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_unsafe_state_and_producer_files() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = tempfile::tempdir().unwrap();
        let shared = root.path().join("shared");
        let private = root.path().join("private");
        fs::create_dir(&private).unwrap();
        fs::set_permissions(&private, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(NotifyState::prepare(&private, &shared, DAY, false).is_err());
        let alias = root.path().join("alias");
        symlink(&private, &alias).unwrap();
        assert!(NotifyState::prepare(&alias, &shared, DAY, false).is_err());
        let fifo = root.path().join("fifo");
        let c = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: c is a live NUL-terminated fixture path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let legitimate = root.path().join("producer.json");
        fs::write(
            &legitimate,
            r#"{"date":"2001-02-03","attempts":[],"successful":false}"#,
        )
        .unwrap();
        assert!(status_message(&legitimate, DAY).contains("今天没有产生有效的任务结果"));
        let linked_status = root.path().join("linked-status");
        symlink(&legitimate, &linked_status).unwrap();
        for file in [&fifo, &linked_status] {
            assert!(status_message(file, DAY).contains("没有读取到今天的任务结果"));
        }
        let oversized = root.path().join("large");
        fs::write(&oversized, vec![b' '; 16385]).unwrap();
        assert!(status_message(&oversized, DAY).contains("没有读取到今天的任务结果"));
    }

    #[cfg(unix)]
    #[test]
    fn import_quarantines_even_a_dangling_legacy_link_and_runs_only_once() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let shared = root.path().join("shared");
        let private = root.path().join("private");
        fs::create_dir(&shared).unwrap();
        symlink(
            root.path().join("nonexistent"),
            shared.join(format!("notified-{DAY}")),
        )
        .unwrap();
        let state = NotifyState::prepare(&private, &shared, DAY, false).unwrap();
        assert!(!state.claim().unwrap());
        assert!(!state.already_notified().unwrap());
        fs::write(shared.join(format!("notified-{DAY}-email")), b"").unwrap();
        assert!(
            NotifyState::prepare(&private, &shared, DAY, true)
                .unwrap()
                .claim()
                .unwrap()
        );
        let alias = root.path().join("alias");
        symlink(&shared, &alias).unwrap();
        assert!(NotifyState::prepare(&alias.join("child"), &shared, DAY, true).is_err());
        assert!(!shared.join("child").exists());
        let missing = root.path().join("missing");
        let dangling = root.path().join("dangling");
        symlink(&missing, &dangling).unwrap();
        assert!(NotifyState::prepare(&dangling.join("child"), &shared, DAY, true).is_err());
        assert!(!missing.exists());
    }
}
