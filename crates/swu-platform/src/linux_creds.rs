//! Atomic writer for Linux `/etc/swu-checkin/credentials.env`, matching `deploy/swu-checkin-set-credentials.py`.

use crate::PlatformError;

/// Quote an environment variable value for systemd `EnvironmentFile`, rejecting NUL and newlines.
pub fn quote_environment_value(value: &str) -> Result<String, PlatformError> {
    if value.contains(['\0', '\n', '\r']) {
        return Err(PlatformError);
    }
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(format!("\"{escaped}\""))
}

/// Format `credentials.env` content for `SWUDK_USERNAME` and `SWUDK_PASSWORD`.
pub fn format_credentials_env(username: &str, password: &str) -> Result<String, PlatformError> {
    let trimmed = username.trim();
    if trimmed.is_empty() || password.is_empty() {
        return Err(PlatformError);
    }
    let quoted_user = quote_environment_value(trimmed)?;
    let quoted_pass = quote_environment_value(password)?;
    Ok(format!(
        "SWUDK_USERNAME={quoted_user}\nSWUDK_PASSWORD={quoted_pass}\n"
    ))
}

/// Atomically write `/etc/swu-checkin/credentials.env` with `0700` parent dir and `0600` file mode.
#[cfg(unix)]
pub fn write_linux_credentials_env(
    path: &std::path::Path,
    username: &str,
    password: &str,
) -> Result<(), PlatformError> {
    use std::fs::{self, DirBuilder};
    use std::io::{self, Write};
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::path::Path;

    let content = format_credentials_env(username, password)?;
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err(PlatformError);
    }

    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut dirs = DirBuilder::new();
    dirs.recursive(true).mode(0o700);
    dirs.create(parent).map_err(|_| PlatformError)?;
    fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).map_err(|_| PlatformError)?;

    let mut tmp = tempfile::Builder::new()
        .prefix(".credentials.")
        .tempfile_in(parent)
        .map_err(|_| PlatformError)?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))
        .map_err(|_| PlatformError)?;
    tmp.write_all(content.as_bytes())
        .map_err(|_| PlatformError)?;
    tmp.as_file().sync_all().map_err(|_| PlatformError)?;

    // Reject if a symlink appeared at the destination before replacing.
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => return Err(PlatformError),
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err(PlatformError),
    }
    tmp.persist(path).map_err(|_| PlatformError)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|_| PlatformError)?;
    Ok(())
}
