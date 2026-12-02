//! Offline interpretation of campus map search results.

use std::f64::consts::PI;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::api_models::{ApiSchemaError, parse_coordinate};

#[derive(Clone, Copy, PartialEq)]
pub struct Coordinates {
    pub latitude: f64,
    pub longitude: f64,
}

#[derive(Clone, Copy, PartialEq)]
pub struct CampusBounds {
    pub name: &'static str,
    pub district: &'static str,
    min_lat: f64,
    max_lat: f64,
    min_lon: f64,
    max_lon: f64,
}

impl CampusBounds {
    pub fn contains(self, latitude: f64, longitude: f64) -> bool {
        (self.min_lat..=self.max_lat).contains(&latitude)
            && (self.min_lon..=self.max_lon).contains(&longitude)
    }
}

pub const BEIBEI_CAMPUS: CampusBounds = CampusBounds {
    name: "beibei",
    district: "北碚",
    min_lat: 29.78,
    max_lat: 29.86,
    min_lon: 106.38,
    max_lon: 106.47,
};
pub const RONGCHANG_CAMPUS: CampusBounds = CampusBounds {
    name: "rongchang",
    district: "荣昌",
    min_lat: 29.37,
    max_lat: 29.44,
    min_lon: 105.55,
    max_lon: 105.63,
};

fn coordinates(lat: f64, lon: f64) -> Result<Coordinates, ApiSchemaError> {
    if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) {
        Ok(Coordinates {
            latitude: lat,
            longitude: lon,
        })
    } else {
        Err(ApiSchemaError)
    }
}

pub fn wgs84_to_gcj02(lat: f64, lon: f64) -> Result<Coordinates, ApiSchemaError> {
    coordinates(lat, lon)?;
    const A: f64 = 6_378_245.0;
    const EE: f64 = 0.006693421622965943;
    let x = lon - 105.0;
    let y = lat - 35.0;
    let waves = |a: f64, b: f64| (a + b) * 2.0 / 3.0;
    let common = waves(20.0 * (6.0 * x * PI).sin(), 20.0 * (2.0 * x * PI).sin());
    let dlat = -100.0
        + 2.0 * x
        + 3.0 * y
        + 0.2 * y * y
        + 0.1 * x * y
        + 0.2 * x.abs().sqrt()
        + common
        + waves(20.0 * (y * PI).sin(), 40.0 * (y * PI / 3.0).sin())
        + waves(160.0 * (y / 12.0 * PI).sin(), 320.0 * (y * PI / 30.0).sin());
    let dlon = 300.0
        + x
        + 2.0 * y
        + 0.1 * x * x
        + 0.1 * x * y
        + 0.1 * x.abs().sqrt()
        + common
        + waves(20.0 * (x * PI).sin(), 40.0 * (x / 3.0 * PI).sin())
        + waves(150.0 * (x / 12.0 * PI).sin(), 300.0 * (x / 30.0 * PI).sin());
    let radians = lat.to_radians();
    let magic = 1.0 - EE * radians.sin().powi(2);
    coordinates(
        lat + dlat * 180.0 / (A * (1.0 - EE) / (magic * magic.sqrt()) * PI),
        lon + dlon * 180.0 / (A / magic.sqrt() * radians.cos() * PI),
    )
}

fn building_name(label: &str, campus: CampusBounds) -> String {
    static STREET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^天生路\d+号").unwrap());
    let compact: String = label.chars().filter(|ch| !ch.is_whitespace()).collect();
    let mut name = compact.as_str();
    if let Some(rest) = name.strip_prefix("重庆") {
        name = rest.strip_prefix('市').unwrap_or(rest);
    }
    if let Some(rest) = name.strip_prefix(campus.district) {
        name = rest.strip_prefix('区').unwrap_or(rest);
    }
    if let Some(street) = STREET.find(name) {
        name = &name[street.end()..];
    }
    name = name.strip_prefix("西南大学").unwrap_or(name);
    let unwrapped = name.strip_prefix(['（', '(']).unwrap_or(name);
    if let Some(rest) = unwrapped
        .strip_prefix(campus.district)
        .and_then(|s| s.strip_prefix("校区"))
    {
        name = rest.strip_prefix(['）', ')']).unwrap_or(rest);
    }
    name.to_owned()
}

const DIGITS: [char; 10] = ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];

fn chinese_digit(s: &str) -> Option<usize> {
    let mut chars = s.chars();
    let first = chars.next()?;
    (chars.next().is_none())
        .then(|| DIGITS.iter().position(|&ch| ch == first))
        .flatten()
}

// Unicode encodes decimal digits in consecutive groups of ten. Adjacent groups
// (e.g. mathematical styles) start again at zero.
fn decimal_digit(c: char) -> Option<usize> {
    if let Some(digit) = c.to_digit(10) {
        return Some(digit as usize);
    }
    static DECIMAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d$").unwrap());
    let is_decimal = |ch: char| DECIMAL.is_match(ch.encode_utf8(&mut [0; 4]));
    if !is_decimal(c) {
        return None;
    }
    let preceding = (0..c as u32)
        .rev()
        .map_while(char::from_u32)
        .take_while(|&ch| is_decimal(ch))
        .count();
    Some(preceding % 10)
}

fn number(s: &str) -> Option<usize> {
    if let Some((left, right)) = s.split_once('十') {
        let tens = if left.is_empty() {
            1
        } else {
            chinese_digit(left)?
        };
        let ones = if right.is_empty() {
            0
        } else {
            chinese_digit(right)?
        };
        return Some(tens * 10 + ones);
    }
    if let Some(n) = chinese_digit(s) {
        return Some(n);
    }
    if s.chars().count() > 2 {
        return None;
    }
    s.chars()
        .try_fold(0, |n, ch| Some(n * 10 + decimal_digit(ch)?))
}

fn chinese_number(n: usize) -> String {
    if n < 10 {
        return DIGITS[n].to_string();
    }
    let mut s = String::new();
    if n >= 20 {
        s.push(DIGITS[n / 10]);
    }
    s.push('十');
    if !n.is_multiple_of(10) {
        s.push(DIGITS[n % 10]);
    }
    s
}

pub fn build_dormitory_queries(building: &str) -> (Vec<String>, CampusBounds, Vec<String>) {
    static BUILDING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([\u{4E00}-\u{9FFF}]{1,3}园)(\d+|[零一二三四五六七八九十百]+)([舍栋号楼]?)$")
            .unwrap()
    });
    let cleaned = building.trim();
    let campus = if cleaned.contains("荣昌") {
        RONGCHANG_CAMPUS
    } else {
        BEIBEI_CAMPUS
    };
    let name = building_name(cleaned, campus);
    let mut tokens = Vec::new();
    if let Some(parts) = BUILDING.captures(&name) {
        if let Some(n) = number(&parts[2]).filter(|n| (1..100).contains(n)) {
            tokens.push(format!("{}{}{}", &parts[1], chinese_number(n), &parts[3]));
            tokens.push(format!("{}{n}{}", &parts[1], &parts[3]));
        } else {
            tokens.push(name);
        }
    }
    let mut queries: Vec<_> = tokens
        .iter()
        .map(|token| format!("{} {token}", campus.district))
        .collect();
    if !cleaned.is_empty() && !queries.iter().any(|query| query == cleaned) {
        queries.push(cleaned.to_owned());
    }
    (queries, campus, tokens)
}

fn unique_candidate(
    candidates: impl Iterator<Item = Coordinates>,
    campus: CampusBounds,
) -> Option<Coordinates> {
    let mut found = None;
    for point in candidates.filter(|p| campus.contains(p.latitude, p.longitude)) {
        if found.is_some_and(|previous| previous != point) {
            return None;
        }
        found = Some(point);
    }
    found
}

pub fn select_amap_candidate(building: &str, payload: &Value) -> Option<Coordinates> {
    let (_, campus, tokens) = build_dormitory_queries(building);
    if !(payload["status"].as_str() == Some("1") || payload["status"].as_i64() == Some(1)) {
        return None;
    }
    let district = format!("{}区", campus.district);
    let candidates = payload["geocodes"].as_array()?.iter().filter_map(|item| {
        if !matches!(item["level"].as_str(), Some("兴趣点" | "门牌号"))
            || item["district"].as_str()? != district
            || !tokens.contains(&building_name(item["formatted_address"].as_str()?, campus))
        {
            return None;
        }
        let (lon, lat) = item["location"].as_str()?.split_once(',')?;
        coordinates(lat.trim().parse().ok()?, lon.trim().parse().ok()?).ok()
    });
    unique_candidate(candidates, campus)
}

pub fn select_nominatim_candidate(building: &str, payload: &Value) -> Option<Coordinates> {
    let (_, campus, tokens) = build_dormitory_queries(building);
    let other = if campus == BEIBEI_CAMPUS {
        RONGCHANG_CAMPUS
    } else {
        BEIBEI_CAMPUS
    };
    let candidates = payload.as_array()?.iter().filter_map(|item| {
        let category = item["category"].as_str()?;
        if category != "building"
            && !(category == "amenity" && item["type"] == "student_accommodation")
        {
            return None;
        }
        let display = item["display_name"].as_str().unwrap_or("");
        if display.contains(other.district) {
            return None;
        }
        let label = match &item["name"] {
            Value::String(name) if !name.is_empty() => name,
            Value::Null | Value::String(_) => display.split(',').next()?,
            _ => return None,
        };
        if !tokens.contains(&building_name(label, campus)) {
            return None;
        }
        Some(Coordinates {
            latitude: parse_coordinate(&item["lat"], -90.0, 90.0).ok()?,
            longitude: parse_coordinate(&item["lon"], -180.0, 180.0).ok()?,
        })
    });
    let point = unique_candidate(candidates, campus)?;
    let converted = wgs84_to_gcj02(point.latitude, point.longitude).ok()?;
    campus
        .contains(converted.latitude, converted.longitude)
        .then_some(converted)
}
