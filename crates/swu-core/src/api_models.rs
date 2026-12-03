//! Parse read-only business responses. Errors never include response values.

use std::fmt;

use chrono::{DateTime, FixedOffset};
use serde::Serialize;
use serde_json::Value;

use crate::{status::VacationStatus, time_utils::parse_swu_datetime};

#[derive(Debug, Clone, Copy)]
pub struct ApiSchemaError;

impl fmt::Display for ApiSchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("业务数据格式无效")
    }
}

impl std::error::Error for ApiSchemaError {}

#[derive(Debug, Clone, Copy)]
pub struct DormitorySchemaError;

impl fmt::Display for DormitorySchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("宿舍数据格式无效")
    }
}

impl std::error::Error for DormitorySchemaError {}

fn text(value: &Value) -> Result<&str, ApiSchemaError> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(ApiSchemaError)
}

fn token(value: &Value) -> Result<&str, ApiSchemaError> {
    value
        .as_str()
        .filter(|s| !s.is_empty() && s.trim() == *s)
        .ok_or(ApiSchemaError)
}

pub fn parse_coordinate(value: &Value, minimum: f64, maximum: f64) -> Result<f64, ApiSchemaError> {
    let number = match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
    .ok_or(ApiSchemaError)?;
    if number.is_finite() && (minimum..=maximum).contains(&number) {
        Ok(number)
    } else {
        Err(ApiSchemaError)
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct StudentProfile {
    pub student_id: String,
}

impl StudentProfile {
    pub fn from_response(value: &Value) -> Result<Self, ApiSchemaError> {
        Ok(Self {
            student_id: text(&value["data"]["subject"]["username"])?.to_owned(),
        })
    }
}

#[derive(Clone)]
pub struct DormitoryAddress {
    pub building: String,
    pub room: String,
}

#[derive(Clone)]
pub struct DormitoryInfo {
    pub latitude: f64,
    pub longitude: f64,
    pub building: String,
    pub room: String,
}

struct DormitoryColumns<'a> {
    address: DormitoryAddress,
    location: Option<&'a Value>,
}

impl<'a> DormitoryColumns<'a> {
    fn parse(columns: &'a [Value]) -> Result<Self, DormitorySchemaError> {
        let mut building = None;
        let mut room = None;
        let mut location = None;
        for item in columns {
            let is_location = match item.get("prop") {
                Some(prop) => prop == "qddz",
                None => ["address", "latitude", "longitude", "qdbj"]
                    .iter()
                    .all(|key| item.get(key).is_some()),
            };
            if is_location && location.replace(item).is_some() {
                return Err(DormitorySchemaError);
            }
            match item.get("prop") {
                Some(prop) if prop == "qsqddd" => building = text(&item["value"]).ok(),
                Some(prop) if prop == "qdbj" => room = text(&item["value"]).ok(),
                _ => {}
            }
        }
        Ok(Self {
            address: DormitoryAddress {
                building: building.ok_or(DormitorySchemaError)?.to_owned(),
                room: room.ok_or(DormitorySchemaError)?.to_owned(),
            },
            location,
        })
    }
}

impl DormitoryInfo {
    pub fn from_response(value: &Value) -> Result<Self, DormitorySchemaError> {
        Self::from_columns(
            value["data"]["columnList"]
                .as_array()
                .ok_or(DormitorySchemaError)?,
        )
    }

    pub fn from_columns(columns: &[Value]) -> Result<Self, DormitorySchemaError> {
        let parsed = DormitoryColumns::parse(columns)?;
        let location = parsed.location.ok_or(DormitorySchemaError)?;
        Ok(Self {
            latitude: parse_coordinate(&location["latitude"], -90.0, 90.0)
                .map_err(|_| DormitorySchemaError)?,
            longitude: parse_coordinate(&location["longitude"], -180.0, 180.0)
                .map_err(|_| DormitorySchemaError)?,
            building: parsed.address.building,
            room: parsed.address.room,
        })
    }

    pub fn extract_address_for_map_fallback(value: &Value) -> Option<DormitoryAddress> {
        let parsed = DormitoryColumns::parse(value["data"]["columnList"].as_array()?).ok()?;
        parsed.location.is_none().then_some(parsed.address)
    }
}

#[derive(Clone, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum JsonId {
    Str(String),
    Int(i64),
}

impl JsonId {
    fn parse(value: &Value) -> Result<Self, ApiSchemaError> {
        match value {
            Value::String(s) if !s.trim().is_empty() => Ok(Self::Str(s.clone())),
            Value::Number(n) => n.as_i64().map(Self::Int).ok_or(ApiSchemaError),
            _ => Err(ApiSchemaError),
        }
    }
}

#[derive(Clone)]
pub struct Transition {
    pub record_id: Option<JsonId>,
    pub form_id: Option<JsonId>,
    pub checkin_status: String,
}

#[derive(Clone)]
pub struct PendingTransition {
    pub record_id: JsonId,
    pub form_id: JsonId,
}

#[derive(Clone)]
pub struct CheckinSubmission {
    pub student: StudentProfile,
    pub dormitory: DormitoryInfo,
    pub transition: PendingTransition,
}

impl Transition {
    pub fn from_record(value: &Value) -> Result<Self, ApiSchemaError> {
        Ok(Self {
            record_id: value.get("id").map(JsonId::parse).transpose()?,
            form_id: value.get("formId").map(JsonId::parse).transpose()?,
            checkin_status: token(&value["qdzt"])?.to_owned(),
        })
    }

    pub fn from_response(value: &Value) -> Result<Option<Self>, ApiSchemaError> {
        value["data"]["records"]
            .as_array()
            .ok_or(ApiSchemaError)?
            .first()
            .map(Self::from_record)
            .transpose()
    }

    pub fn is_checked_in(&self) -> bool {
        self.checkin_status == "已签到"
    }

    pub fn require_pending(&self) -> Result<PendingTransition, ApiSchemaError> {
        Ok(PendingTransition {
            record_id: self.record_id.clone().ok_or(ApiSchemaError)?,
            form_id: self.form_id.clone().ok_or(ApiSchemaError)?,
        })
    }
}

type LeaveInterval = (DateTime<FixedOffset>, DateTime<FixedOffset>);

fn approved_leave(record: &Value) -> Result<Option<LeaveInterval>, ApiSchemaError> {
    if token(&record["lcztmc"])? != "已同意" {
        return Ok(None);
    }
    let start = parse_swu_datetime(text(&record["kssj"])?).map_err(|_| ApiSchemaError)?;
    let end = parse_swu_datetime(text(&record["jssj"])?).map_err(|_| ApiSchemaError)?;
    if end < start {
        return Err(ApiSchemaError);
    }
    Ok(Some((start, end)))
}

#[derive(Default)]
pub struct LeaveRecords {
    approved: Vec<LeaveInterval>,
    pub malformed: bool,
}

impl LeaveRecords {
    pub fn from_response(value: &Value) -> Result<Self, ApiSchemaError> {
        Ok(Self::from_items(
            value["data"]["records"].as_array().ok_or(ApiSchemaError)?,
        ))
    }

    pub fn from_items(items: &[Value]) -> Self {
        let mut result = Self::default();
        for record in items {
            match approved_leave(record) {
                Ok(Some(interval)) => result.approved.push(interval),
                Err(_) => result.malformed = true,
                Ok(None) => {}
            }
        }
        result
    }

    /// Merge a parsed page, preserving malformed records from every page.
    pub fn extend(&mut self, page: Self) {
        self.approved.extend(page.approved);
        self.malformed |= page.malformed;
    }

    pub fn evaluate(&self, now: DateTime<FixedOffset>) -> VacationStatus {
        if self
            .approved
            .iter()
            .any(|(start, end)| *start <= now && now <= *end)
        {
            VacationStatus::ActiveLeave
        } else if self.malformed {
            VacationStatus::Unknown
        } else {
            VacationStatus::NoActiveLeave
        }
    }
}

/// Classify an already-received response, honoring explicit failure first.
pub fn business_response_succeeded(value: &Value) -> bool {
    fn signal<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Value> {
        [value, &value["data"]]
            .into_iter()
            .find_map(|object| keys.iter().find_map(|key| object.get(key)))
    }
    let code = signal(value, &["code", "status"]).filter(|v| !v.is_null());
    if let Some(code) = code {
        let accepted = match code {
            Value::String(s) => matches!(
                s.trim().to_ascii_lowercase().as_str(),
                "0" | "200" | "20000" | "00000" | "ok" | "success" | "true"
            ),
            Value::Number(n) => matches!(n.as_u64(), Some(0 | 200 | 20000)),
            Value::Bool(b) => *b,
            _ => false,
        };
        if !accepted {
            return false;
        }
    }
    match signal(value, &["success", "result", "ok"]) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) if n.as_f64() == Some(0.0) => false,
        Some(Value::Number(n)) if n.as_f64() == Some(1.0) => true,
        Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "false" | "0" | "fail" | "failed" | "error" => false,
            "success" | "ok" | "true" | "1" => true,
            _ => code.is_some(),
        },
        _ => code.is_some(),
    }
}
