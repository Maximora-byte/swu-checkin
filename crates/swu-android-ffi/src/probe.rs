//! Credential-free environment probe exported to Android diagnostics.

use std::fs::{self, DirBuilder};
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use reqwest::blocking::Client;
use reqwest::redirect::Policy;
use serde_json::{Value, json};
use swu_core::oauth_flow::validate_trusted_swu_url;
use swu_core::status::CheckinStatus;
use swu_core::time_utils::parse_swu_datetime;
use swu_platform::lock::RuntimeLock;

#[derive(Debug)]
struct ProbeError;

fn check_ocr_not_loaded() -> bool {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if let Ok(maps) = fs::read_to_string("/proc/self/maps") {
        return !maps.to_ascii_lowercase().contains("onnxruntime");
    }
    true
}

fn check_timezone() -> bool {
    parse_swu_datetime("2026-01-01 00:00").is_ok_and(|dt| dt.offset().local_minus_utc() == 28_800)
}

fn ensure_probe_dir(private_dir: &str) -> Result<std::path::PathBuf, ProbeError> {
    let root = Path::new(private_dir);
    if !root.is_absolute() {
        return Err(ProbeError);
    }
    let root_meta = fs::symlink_metadata(root).map_err(|_| ProbeError)?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(ProbeError);
    }
    let probe = root.join("feasibility");
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(&probe) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(ProbeError),
    }
    let probe_meta = fs::symlink_metadata(&probe).map_err(|_| ProbeError)?;
    if probe_meta.file_type().is_symlink() || !probe_meta.is_dir() {
        return Err(ProbeError);
    }
    Ok(probe)
}

fn check_private_storage(probe_dir: &Path) -> Result<bool, ProbeError> {
    let mut temp = tempfile::Builder::new()
        .prefix("write-test-")
        .tempfile_in(probe_dir)
        .map_err(|_| ProbeError)?;
    temp.write_all(b"synthetic test only")
        .map_err(|_| ProbeError)?;
    temp.flush().map_err(|_| ProbeError)?;
    let contents = fs::read(temp.path()).map_err(|_| ProbeError)?;
    Ok(contents == b"synthetic test only")
}

fn check_lock_roundtrip(probe_dir: &Path) -> Result<(bool, bool), ProbeError> {
    let lock_path = probe_dir.join("formal.lock");
    let held = RuntimeLock::acquire(&lock_path)
        .map_err(|_| ProbeError)?
        .ok_or(ProbeError)?;
    let contention = RuntimeLock::acquire(&lock_path)
        .map_err(|_| ProbeError)?
        .is_none();
    drop(held);
    let released = RuntimeLock::acquire(&lock_path)
        .map_err(|_| ProbeError)?
        .is_some();
    Ok((contention, released))
}

fn build_strict_https_client() -> Result<Client, ProbeError> {
    Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| ProbeError)
}

fn check_public_https(client: &Client) -> bool {
    // Public, non-account endpoint. No redirects, cookies, or user data.
    client
        .get("https://www.python.org/robots.txt")
        .send()
        .is_ok_and(|response| response.status().as_u16() == 200)
}

/// Run credential-free runtime environment checks and return fixed JSON without paths or errors.
#[uniffi::export]
pub fn run_environment_probe(private_dir: String, with_https: bool) -> String {
    let core_ready =
        CheckinStatus::NoTask.code() == 0 && !CheckinStatus::NoTask.message().is_empty();
    let ocr_not_loaded = check_ocr_not_loaded();
    let timezone = check_timezone();

    let mut private_storage = false;
    let mut formal_lock_contention = false;
    let mut formal_lock_released = false;
    let mut tls_verification = false;
    let mut https_value = Value::String("not_run".to_owned());
    let mut unexpected_failure = false;

    let fallible = || -> Result<(), ProbeError> {
        let probe_dir = ensure_probe_dir(&private_dir)?;
        private_storage = check_private_storage(&probe_dir)?;
        let (contention, released) = check_lock_roundtrip(&probe_dir)?;
        formal_lock_contention = contention;
        formal_lock_released = released;
        let client = build_strict_https_client()?;
        tls_verification = validate_trusted_swu_url("http://of.swu.edu.cn/", None, None).is_err();
        if with_https {
            https_value = Value::Bool(check_public_https(&client));
        }
        Ok(())
    };

    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(fallible))
        .ok()
        .and_then(Result::ok)
        .is_none()
    {
        unexpected_failure = true;
    }

    let https_ok = !with_https || https_value.as_bool() == Some(true);
    let passed = !unexpected_failure
        && core_ready
        && ocr_not_loaded
        && timezone
        && private_storage
        && formal_lock_contention
        && formal_lock_released
        && tls_verification
        && https_ok;

    let mut report = json!({
        "core_ready": core_ready,
        "ocr_not_loaded": ocr_not_loaded,
        "timezone": timezone,
        "private_storage": private_storage,
        "formal_lock_contention": formal_lock_contention,
        "formal_lock_released": formal_lock_released,
        "tls_verification": tls_verification,
        "https": https_value,
        "passed": passed,
    });
    if unexpected_failure && let Some(map) = report.as_object_mut() {
        map.insert("unexpected_failure".to_owned(), Value::Bool(true));
    }
    report.to_string()
}
