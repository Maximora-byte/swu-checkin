use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::lock::RuntimeLockError;

fn trimmed_var(name: &str) -> Option<OsString> {
    let value = env::var_os(name)?;
    let trimmed = value
        .to_str()
        .map(|s| OsString::from(s.trim()))
        .unwrap_or(value);
    (!trimmed.is_empty()).then_some(trimmed)
}

pub fn default_lock_path() -> Result<PathBuf, RuntimeLockError> {
    if let Some(path) = trimmed_var("SWUDK_LOCK_FILE") {
        return override_path(Path::new(&path), env::home_dir().as_deref());
    }
    #[cfg(windows)]
    {
        Ok(trimmed_var("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(env::temp_dir)
            .join("SWUCheckin")
            .join("checkin.lock"))
    }
    #[cfg(unix)]
    {
        if let Some(path) = trimmed_var("XDG_RUNTIME_DIR") {
            return Ok(PathBuf::from(path).join("swu-checkin.lock"));
        }
        // SAFETY: getuid takes no arguments and returns the real uid, as in Python.
        Ok(env::temp_dir().join(format!("swu-checkin-{}.lock", unsafe { libc::getuid() })))
    }
}

pub fn default_app_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        let local = trimmed_var("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| env::home_dir().map(|p| p.join("AppData").join("Local")))
            .unwrap_or_else(env::temp_dir);
        local.join("SWUCheckin")
    }
    #[cfg(target_os = "macos")]
    {
        env::home_dir()
            .unwrap_or_else(env::temp_dir)
            .join("Library/Application Support/SWUCheckin")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        trimmed_var("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| {
                env::home_dir()
                    .unwrap_or_else(env::temp_dir)
                    .join(".local/state")
            })
            .join("swu-checkin")
    }
}

fn override_path(path: &Path, home: Option<&Path>) -> Result<PathBuf, RuntimeLockError> {
    if path.is_absolute() {
        return Ok(path.to_owned());
    }
    let suffix = path.strip_prefix("~").map_err(|_| RuntimeLockError)?;
    let home = home.filter(|p| p.is_absolute()).ok_or(RuntimeLockError)?;
    Ok(home.join(suffix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_path_must_be_absolute_after_expanding_home() {
        let home = std::env::current_dir().unwrap();
        assert_eq!(
            override_path(Path::new("~/checkin.lock"), Some(&home)).unwrap(),
            home.join("checkin.lock")
        );
        assert!(override_path(Path::new("relative/sensitive-lock"), Some(&home)).is_err());
    }
}
