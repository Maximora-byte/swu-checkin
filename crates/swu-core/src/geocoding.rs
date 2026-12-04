//! Campus map result parsing and bounded read-only provider transport.

use std::f64::consts::PI;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::api_models::{ApiSchemaError, DormitorySchemaError, parse_coordinate};

#[derive(Clone, Copy, PartialEq)]
pub struct Coordinates {
    pub latitude: f64,
    pub longitude: f64,
}

#[derive(Clone, Copy, PartialEq)]
pub struct CampusBounds {
    pub name: &'static str,
    pub district: &'static str,
    pub viewbox: &'static str,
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
    viewbox: "106.38,29.86,106.47,29.78",
    min_lat: 29.78,
    max_lat: 29.86,
    min_lon: 106.38,
    max_lon: 106.47,
};
pub const RONGCHANG_CAMPUS: CampusBounds = CampusBounds {
    name: "rongchang",
    district: "荣昌",
    viewbox: "105.55,29.44,105.63,29.37",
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

fn campus_prefix_parts(campus: CampusBounds) -> (&'static [&'static str], &'static str) {
    if campus == RONGCHANG_CAMPUS {
        (&["昌州街道"], "学院路")
    } else {
        (&["天生街道", "北温泉街道"], "天生路")
    }
}

fn strip_road_number<'a>(name: &'a str, road: &str) -> &'a str {
    let Some(mut rest) = name.strip_prefix(road) else {
        return name;
    };
    let mut digits = 0usize;
    while let Some(ch) = rest.chars().next()
        && decimal_digit(ch).is_some()
    {
        digits += 1;
        rest = &rest[ch.len_utf8()..];
    }
    if digits > 0
        && let Some(after_hao) = rest.strip_prefix('号')
    {
        return after_hao;
    }
    name
}

fn building_name(label: &str, campus: CampusBounds) -> String {
    let compact: String = label.chars().filter(|ch| !ch.is_whitespace()).collect();
    let mut name = compact.as_str();
    if let Some(rest) = name.strip_prefix("重庆") {
        name = rest.strip_prefix('市').unwrap_or(rest);
    }
    if let Some(rest) = name.strip_prefix(campus.district) {
        if let Some(after_qu) = rest.strip_prefix('区') {
            name = after_qu;
        } else if !rest.starts_with("校区") {
            name = rest;
        }
    }
    let (subdistricts, road) = campus_prefix_parts(campus);
    if let Some(rest) = subdistricts.iter().find_map(|sub| name.strip_prefix(sub)) {
        name = rest;
    }
    name = strip_road_number(name, road);
    loop {
        if let Some(rest) = name.strip_prefix("西南大学") {
            name = rest;
            continue;
        }
        let unwrapped = name.strip_prefix(['（', '(']).unwrap_or(name);
        if let Some(rest) = unwrapped
            .strip_prefix(campus.district)
            .and_then(|s| s.strip_prefix("校区"))
        {
            name = rest.strip_prefix(['）', ')']).unwrap_or(rest);
            continue;
        }
        break;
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

const MAX_MAP_REQUEST_BYTES: usize = 8192;
const MAX_MAP_RESPONSE_BYTES: usize = 256 * 1024;

pub enum MapProvider {
    Amap,
    Nominatim,
}

#[derive(Debug)]
pub struct MapTransportError;

impl std::fmt::Display for MapTransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("地图请求失败")
    }
}

impl std::error::Error for MapTransportError {}

/// Fetch a bounded JSON document from a public map provider.
pub fn fetch_map_json(
    provider: MapProvider,
    parameters: &[(&str, &str)],
    timeout: std::time::Duration,
) -> Result<Value, MapTransportError> {
    let endpoint = match provider {
        MapProvider::Amap => "https://restapi.amap.com/v3/geocode/geo",
        MapProvider::Nominatim => "https://nominatim.openstreetmap.org/search",
    };
    fetch_map_json_at(endpoint, parameters, timeout)
}

/// Resolve dormitory coordinates via optional Amap API key or zero-config Nominatim.
pub fn resolve_dormitory_coordinates(
    building: &str,
    timeout: std::time::Duration,
    amap_api_key: Option<&str>,
) -> Result<Coordinates, DormitorySchemaError> {
    let cleaned = building.trim();
    if cleaned.is_empty() {
        return Err(DormitorySchemaError);
    }
    let (queries, bounds, tokens) = build_dormitory_queries(cleaned);
    if tokens.is_empty() {
        return Err(DormitorySchemaError);
    }
    let env_key = if amap_api_key.is_none() {
        std::env::var("SWUDK_AMAP_KEY").ok()
    } else {
        None
    };
    let resolved_key = amap_api_key
        .or(env_key.as_deref())
        .map(str::trim)
        .filter(|k| !k.is_empty());

    if let Some(key) = resolved_key
        && let Ok(payload) = fetch_map_json(
            MapProvider::Amap,
            &[("key", key), ("address", cleaned), ("city", "重庆")],
            timeout,
        )
        && let Some(coords) = select_amap_candidate(cleaned, &payload)
    {
        return Ok(coords);
    }

    for query in &queries {
        if let Ok(payload) = fetch_map_json(
            MapProvider::Nominatim,
            &[
                ("q", query.as_str()),
                ("format", "jsonv2"),
                ("limit", "5"),
                ("countrycodes", "cn"),
                ("viewbox", bounds.viewbox),
                ("bounded", "1"),
            ],
            timeout,
        ) && let Some(coords) = select_nominatim_candidate(cleaned, &payload)
        {
            return Ok(coords);
        }
    }

    Err(DormitorySchemaError)
}

fn fetch_map_json_at(
    endpoint: &str,
    parameters: &[(&str, &str)],
    timeout: std::time::Duration,
) -> Result<Value, MapTransportError> {
    use std::io::Read;

    // Bound allocations before percent-encoding and check the encoded size separately.
    let mut raw_size = endpoint.len();
    for (name, value) in parameters {
        raw_size = raw_size
            .saturating_add(name.len())
            .saturating_add(value.len())
            .saturating_add(2);
        if raw_size > MAX_MAP_REQUEST_BYTES {
            return Err(MapTransportError);
        }
    }
    if timeout.is_zero() {
        return Err(MapTransportError);
    }
    let url = reqwest::Url::parse_with_params(endpoint, parameters.iter().copied())
        .map_err(|_| MapTransportError)?;
    if url.as_str().len() > MAX_MAP_REQUEST_BYTES {
        return Err(MapTransportError);
    }

    let builder = reqwest::blocking::Client::builder()
        .user_agent(concat!("swu-checkin/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout);
    #[cfg(test)]
    let builder = builder.no_proxy();
    let client = builder.build().map_err(|_| MapTransportError)?;
    let response = client.get(url).send().map_err(|_| MapTransportError)?;
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|n| n > MAX_MAP_RESPONSE_BYTES as u64)
    {
        return Err(MapTransportError);
    }
    let mut body = Vec::new();
    response
        .take(MAX_MAP_RESPONSE_BYTES as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|_| MapTransportError)?;
    if body.len() > MAX_MAP_RESPONSE_BYTES {
        return Err(MapTransportError);
    }
    serde_json::from_slice(&body).map_err(|_| MapTransportError)
}

#[cfg(test)]
mod map_transport_tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::thread;
    use std::time::Duration;

    fn fixture(reply: Vec<u8>) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}/fixture", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request = BufReader::new(&stream);
            let mut lines = request.lines().map(Result::unwrap);
            let first = lines.next().unwrap();
            for line in lines {
                if line.is_empty() {
                    break;
                }
            }
            // A client may close before reading an oversized response.
            let _ = stream.write_all(&reply);
            first
        });
        (url, server)
    }

    fn get(reply: Vec<u8>) -> Result<Value, MapTransportError> {
        let (url, server) = fixture(reply);
        let result = fetch_map_json_at(&url, &[("q", "fixture value")], Duration::from_secs(2));
        assert_eq!(
            server.join().unwrap(),
            "GET /fixture?q=fixture+value HTTP/1.1"
        );
        result
    }

    #[test]
    fn synthetic_provider_responses_match_offline_parsers() {
        let cases: Value = serde_json::from_str(include_str!(
            "../../../tests/contract/golden/geocoding_vectors.json"
        ))
        .unwrap();
        for row in cases["providers"].as_array().unwrap() {
            let mut reply = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
            reply.extend(serde_json::to_vec(&row["input"]).unwrap());
            let payload = get(reply).unwrap();
            assert_eq!(payload, row["input"]);
            let building = row["building"].as_str().unwrap();
            let result = match row["provider"].as_str().unwrap() {
                "amap" => select_amap_candidate(building, &payload),
                "nominatim" => select_nominatim_candidate(building, &payload),
                _ => panic!("unknown fixture provider"),
            };
            assert_eq!(result.is_some(), !row["expected"].is_null());
        }
    }

    #[test]
    fn redirects_and_oversized_queries_never_reach_destination() {
        let target = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        target.set_nonblocking(true).unwrap();
        let url = format!("http://{}/secret", target.local_addr().unwrap());
        let redirect =
            format!("HTTP/1.1 302 Found\r\nLocation: {url}\r\nContent-Length: 0\r\n\r\n");
        assert!(get(redirect.into_bytes()).is_err());
        assert!(
            fetch_map_json_at(
                &url,
                &[("q", &"x".repeat(MAX_MAP_REQUEST_BYTES))],
                Duration::from_secs(2)
            )
            .is_err()
        );
        assert_eq!(
            target.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn oversized_and_malformed_responses_produce_fixed_errors() {
        // No Content-Length: enforce the limit while reading the body.
        let mut oversized = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n[]".to_vec();
        oversized.extend(std::iter::repeat_n(b' ', MAX_MAP_RESPONSE_BYTES));
        for reply in [
            oversized,
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                MAX_MAP_RESPONSE_BYTES + 1
            )
            .into_bytes(),
            b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nprivate-body".to_vec(),
            b"HTTP/1.1 500 Internal Server Error\r\nConnection: close\r\n\r\nprivate-body".to_vec(),
        ] {
            let error = get(reply).unwrap_err();
            assert_eq!(error.to_string(), "地图请求失败");
            assert_eq!(format!("{error:?}"), "MapTransportError");
        }
    }
}
