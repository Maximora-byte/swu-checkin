//! Shared non-sensitive status history, compatible with the Python producer.

use std::{fmt, fs, io::Write, path::Path};

use chrono::{Datelike, NaiveDate, SecondsFormat, Weekday};
use serde::Serialize;
use serde_json::Value;
use swu_core::{status::CheckinStatus, time_utils::now_shanghai};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StatusStorageError(&'static str);

impl fmt::Display for StatusStorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for StatusStorageError {}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct StoredAttempt {
    pub at: String,
    pub code: u8,
    pub message: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct StoredRunStatus {
    pub date: String,
    pub attempts: Vec<StoredAttempt>,
    pub successful: bool,
}

const MAX_ATTEMPTS: usize = 10;
const WRITE_ERROR: StatusStorageError = StatusStorageError("本地状态文件无效或不可访问");

fn decimal(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(bytes.iter().fold(0, |n, b| n * 10 + u32::from(*b - b'0')))
}

// Python date.fromisoformat accepts basic/extended calendar and ISO week dates.
fn iso_date(s: &str) -> Option<NaiveDate> {
    let bytes = s.as_bytes();
    let year = decimal(bytes.get(..4)?)? as i32;
    if year == 0 {
        return None;
    }
    let tail = &bytes[4..];
    let date = match tail {
        [m1, m2, d1, d2] if m1.is_ascii_digit() => {
            NaiveDate::from_ymd_opt(year, decimal(&[*m1, *m2])?, decimal(&[*d1, *d2])?)
        }
        [b'-', m1, m2, b'-', d1, d2] if *m1 != b'W' => {
            NaiveDate::from_ymd_opt(year, decimal(&[*m1, *m2])?, decimal(&[*d1, *d2])?)
        }
        _ => {
            let (week, day) = match tail {
                [b'W', a, b] | [b'-', b'W', a, b] => (decimal(&[*a, *b])?, 1),
                [b'W', a, b, d] | [b'-', b'W', a, b, b'-', d] => {
                    (decimal(&[*a, *b])?, decimal(&[*d])?)
                }
                _ => return None,
            };
            NaiveDate::from_isoywd_opt(
                year,
                week,
                Weekday::try_from(day.checked_sub(1)? as u8).ok()?,
            )
        }
    }?;
    (1..=9999).contains(&date.year()).then_some(date)
}

// The same HH[[:]MM[[:]SS]][.fraction] syntax is used for times and UTC offsets.
fn iso_clock(s: &str, offset: bool) -> bool {
    let (clock, fraction) = s
        .split_once(['.', ','])
        .map_or((s, None), |(c, f)| (c, Some(f)));
    if fraction.is_some_and(|f| f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit())) {
        return false;
    }
    let digits = clock.as_bytes();
    let parts: (&[u8], &[u8], &[u8]) = match digits {
        [_, _] => (digits, b"00", b"00"),
        [_, _, _, _] => (&digits[..2], &digits[2..], b"00"),
        [_, _, b':', _, _] => (&digits[..2], &digits[3..], b"00"),
        [_, _, _, _, _, _] => (&digits[..2], &digits[2..4], &digits[4..]),
        [_, _, b':', _, _, b':', _, _] => (&digits[..2], &digits[3..5], &digits[6..]),
        _ => return false,
    };
    let (Some(h), Some(m), Some(sec)) = (decimal(parts.0), decimal(parts.1), decimal(parts.2))
    else {
        return false;
    };
    if offset {
        h * 3600 + m * 60 + sec < 86400
    } else {
        h < 24 && m < 60 && sec < 60
    }
}

fn iso_datetime(s: &str) -> bool {
    for len in [10, 8, 7] {
        let Some((date, tail)) = s.split_at_checked(len) else {
            continue;
        };
        if iso_date(date).is_none() {
            continue;
        }
        if tail.is_empty() {
            return true;
        }
        // datetime.fromisoformat accepts a single Unicode separator (usually T or space).
        let mut chars = tail.chars();
        chars.next();
        let time = chars.as_str();
        if let Some(utc) = time.strip_suffix('Z') {
            return iso_clock(utc, false);
        }
        if let Some((clock, zone)) = time.split_once(['+', '-']) {
            return iso_clock(clock, false) && iso_clock(zone, true);
        }
        return iso_clock(time, false);
    }
    false
}

pub fn parse_run_status(value: &Value) -> Result<StoredRunStatus, StatusStorageError> {
    let structure_error = StatusStorageError("本地状态文件结构无效");
    let field_error = StatusStorageError("本地状态文件字段无效");
    let record_error = StatusStorageError("本地状态记录无效");
    let code_error = StatusStorageError("本地状态码无效");
    let object = value.as_object().ok_or(structure_error)?;
    if object.len() != 3
        || !["date", "successful", "attempts"]
            .iter()
            .all(|k| object.contains_key(*k))
    {
        return Err(structure_error);
    }
    let date = value["date"].as_str().ok_or(field_error)?;
    let successful = value["successful"].as_bool().ok_or(field_error)?;
    iso_date(date).ok_or(StatusStorageError("本地状态日期无效"))?;
    let rows = value["attempts"]
        .as_array()
        .filter(|rows| rows.len() <= MAX_ATTEMPTS)
        .ok_or(record_error)?;
    let mut attempts = Vec::with_capacity(rows.len());
    let mut any_success = false;
    for row in rows {
        let fields = row.as_object().ok_or(record_error)?;
        if fields.len() != 3
            || !["at", "code", "message"]
                .iter()
                .all(|k| fields.contains_key(*k))
        {
            return Err(record_error);
        }
        let status = row["code"]
            .as_u64()
            .and_then(|n| u8::try_from(n).ok())
            .and_then(CheckinStatus::from_code)
            .filter(|s| *s != CheckinStatus::ProbePending)
            .ok_or(code_error)?;
        let at = row["at"].as_str().ok_or(record_error)?;
        if row["message"].as_str() != Some(status.message()) {
            return Err(record_error);
        }
        if !iso_datetime(at) {
            return Err(StatusStorageError("本地状态时间无效"));
        }
        any_success |= status.is_successful_checkin();
        attempts.push(StoredAttempt {
            at: at.into(),
            code: status.code(),
            message: status.message().into(),
        });
    }
    if successful != any_success {
        return Err(StatusStorageError("本地状态成功标记不一致"));
    }
    Ok(StoredRunStatus {
        date: date.into(),
        attempts,
        successful,
    })
}

pub fn load_run_status(path: &Path) -> Result<Option<StoredRunStatus>, StatusStorageError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(StatusStorageError("无法读取本地状态文件")),
    };
    let value =
        serde_json::from_slice(&bytes).map_err(|_| StatusStorageError("无法读取本地状态文件"))?;
    parse_run_status(&value).map(Some)
}

/// The formal execution lock serializes producers. Publishing the complete
/// document by rename also lets an independent notifier read during a write.
pub fn record_run_status(path: &Path, status: CheckinStatus) -> Result<(), StatusStorageError> {
    if status == CheckinStatus::ProbePending {
        return Err(StatusStorageError("本地状态码无效"));
    }
    let now = now_shanghai();
    let date = now.date_naive().to_string();
    let mut attempts = load_run_status(path)
        .ok()
        .flatten()
        .filter(|old| old.date == date)
        .map(|old| old.attempts)
        .unwrap_or_default();
    if attempts.len() == MAX_ATTEMPTS {
        attempts.remove(0);
    }
    attempts.push(StoredAttempt {
        at: now.to_rfc3339_opts(SecondsFormat::Secs, false),
        code: status.code(),
        message: status.message().into(),
    });
    let successful = attempts.iter().any(|a| {
        CheckinStatus::from_code(a.code).is_some_and(CheckinStatus::is_successful_checkin)
    });
    let payload = StoredRunStatus {
        date,
        attempts,
        successful,
    };
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut dirs = fs::DirBuilder::new();
    dirs.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dirs.mode(0o700);
    }
    dirs.create(parent).map_err(|_| WRITE_ERROR)?;
    let mut temp = tempfile::Builder::new()
        .prefix(".status.")
        .tempfile_in(parent)
        .map_err(|_| WRITE_ERROR)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o640))
            .map_err(|_| WRITE_ERROR)?;
    }
    serde_json::to_writer(temp.as_file_mut(), &payload).map_err(|_| WRITE_ERROR)?;
    let newline: &[u8] = if cfg!(windows) { b"\r\n" } else { b"\n" };
    temp.write_all(newline).map_err(|_| WRITE_ERROR)?;
    temp.as_file().sync_all().map_err(|_| WRITE_ERROR)?;
    temp.persist(path).map_err(|_| WRITE_ERROR)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_python_iso_fields_and_rejects_malformed_records() {
        let attempt = json!({"at":"2026-12-03 01:02:03","code":2,"message":"已签到"});
        let valid = json!({"date":"2026-12-03","successful":true,"attempts":[attempt]});
        assert_eq!(
            parse_run_status(&valid).unwrap().attempts[0].at,
            "2026-12-03 01:02:03"
        );
        for (key, val) in [
            ("date", json!("2026-02-29")),
            ("successful", json!(false)),
            ("successful", json!(1)),
            ("secret", json!("sentinel")),
            ("attempts", json!(vec![attempt.clone(); 11])),
        ] {
            let mut bad = valid.clone();
            bad[key] = val;
            assert!(parse_run_status(&bad).is_err());
        }
        for (key, val) in [
            ("code", json!(true)),
            ("code", json!(6)),
            ("code", json!(2.0)),
            ("at", json!("bad")),
            ("message", json!("sentinel")),
            ("extra", json!(0)),
        ] {
            let mut bad = valid.clone();
            bad["attempts"][0][key] = val;
            let e = parse_run_status(&bad).unwrap_err();
            assert!(!format!("{e} {e:?}").contains("sentinel"));
        }
        for iso in [
            "2001-02-03",
            "2001-02-03T11:12:13.123456+08:00",
            "20010203T111213Z",
            "2001-W05-6",
            "2001-W05",
        ] {
            let mut compatible = valid.clone();
            compatible["attempts"][0]["at"] = json!(iso);
            assert!(parse_run_status(&compatible).is_ok(), "{iso}");
        }
    }

    #[test]
    fn writing_keeps_ten_same_day_records_and_restarts_bad_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status.json");
        assert!(load_run_status(&path).unwrap().is_none());
        let old = json!({"date":"2001-01-01","attempts":[{"at":"2001-01-01T01:00:00","code":2,"message":"已签到"}],"successful":true}).to_string();
        for bytes in [b"broken".as_slice(), &[0xff], old.as_bytes()] {
            std::fs::write(&path, bytes).unwrap();
            record_run_status(&path, CheckinStatus::Success).unwrap();
            assert_eq!(load_run_status(&path).unwrap().unwrap().attempts.len(), 1);
        }
        for _ in 0..10 {
            record_run_status(&path, CheckinStatus::DataError).unwrap();
        }
        let data = load_run_status(&path).unwrap().unwrap();
        assert_eq!(data.attempts.len(), 10);
        assert!(!data.successful);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o640
            );
        }
    }

    #[test]
    fn failed_replacement_keeps_destination_and_removes_only_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status.json");
        fs::create_dir(&path).unwrap();
        let marker = path.join("marker");
        fs::write(&marker, b"preserved").unwrap();
        assert!(record_run_status(&path, CheckinStatus::Success).is_err());
        assert_eq!(fs::read(marker).unwrap(), b"preserved");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
