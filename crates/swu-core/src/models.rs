//! Non-sensitive, versioned results shared by CLI and automation consumers.

use std::fmt;

use serde::Serialize;
use serde_json::Value;

use crate::status::CheckinStatus;

const SCHEMA_VERSION: u8 = 1;
const FIELDS: [&str; 7] = [
    "schema_version",
    "mode",
    "status",
    "code",
    "message",
    "attempts",
    "duration_ms",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RunMode {
    Checkin,
    Probe,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SchemaError;

impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("运行结果格式无效")
    }
}

impl std::error::Error for SchemaError {}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct CheckinResult {
    pub schema_version: u8,
    pub mode: RunMode,
    pub status: &'static str,
    pub code: u8,
    pub message: &'static str,
    pub attempts: u32,
    pub duration_ms: u64,
}

impl CheckinResult {
    pub fn from_status(
        status: CheckinStatus,
        attempts: u32,
        duration_ms: u64,
        mode: RunMode,
    ) -> Result<Self, SchemaError> {
        if attempts == 0
            || matches!(
                (mode, status),
                (RunMode::Checkin, CheckinStatus::ProbePending)
                    | (RunMode::Probe, CheckinStatus::Success)
            )
        {
            return Err(SchemaError);
        }
        Ok(Self {
            schema_version: SCHEMA_VERSION,
            mode,
            status: status.status_name(),
            code: status.code(),
            message: status.message(),
            attempts,
            duration_ms,
        })
    }

    pub fn from_json_str(raw: &str) -> Result<Self, SchemaError> {
        let value: Value = serde_json::from_str(raw).map_err(|_| SchemaError)?;
        let fields = value.as_object().ok_or(SchemaError)?;
        if fields.len() != FIELDS.len()
            || !FIELDS.iter().all(|key| fields.contains_key(*key))
            || fields["schema_version"].as_u64() != Some(u64::from(SCHEMA_VERSION))
        {
            return Err(SchemaError);
        }
        let mode = match fields["mode"].as_str() {
            Some("checkin") => RunMode::Checkin,
            Some("probe") => RunMode::Probe,
            _ => return Err(SchemaError),
        };
        let code =
            u8::try_from(fields["code"].as_u64().ok_or(SchemaError)?).map_err(|_| SchemaError)?;
        let status = CheckinStatus::from_code(code).ok_or(SchemaError)?;
        if fields["status"].as_str() != Some(status.status_name())
            || fields["message"].as_str() != Some(status.message())
        {
            return Err(SchemaError);
        }
        let attempts = u32::try_from(fields["attempts"].as_u64().ok_or(SchemaError)?)
            .map_err(|_| SchemaError)?;
        let duration_ms = fields["duration_ms"].as_u64().ok_or(SchemaError)?;
        Self::from_status(status, attempts, duration_ms, mode)
    }

    pub fn to_json_compact(&self) -> String {
        // The schema contains only strings, integers and a unit enum.
        serde_json::to_string(self).expect("schema v1 result is serializable")
    }
}
