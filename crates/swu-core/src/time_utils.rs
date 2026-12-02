use chrono::{DateTime, FixedOffset, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Asia::Shanghai;

#[derive(Debug, PartialEq, Eq)]
pub struct TimeError;

pub fn now_shanghai() -> DateTime<FixedOffset> {
    Utc::now().with_timezone(&Shanghai).fixed_offset()
}

pub fn today_shanghai() -> String {
    now_shanghai().date_naive().to_string()
}

pub fn parse_swu_datetime(value: &str) -> Result<DateTime<FixedOffset>, TimeError> {
    let local = NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M").map_err(|_| TimeError)?;
    Shanghai
        .from_local_datetime(&local)
        .earliest()
        .map(|dt| dt.fixed_offset())
        .ok_or(TimeError)
}

pub fn epoch_milliseconds() -> i64 {
    Utc::now().timestamp_millis()
}
