//! Private, atomically replaced coordinate history shared with the Python client.
//! Readers open the existing file without creating state. A write creates missing
//! parent directories and replaces the history file using a temporary peer.
//! Callers sharing a path must serialize writers around the full read-modify-write.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use chrono::SecondsFormat;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::api_models::parse_coordinate;
use crate::geocoding::{Coordinates, build_dormitory_queries};
use crate::time_utils::now_shanghai;

const LIMIT: usize = 30;

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CoordinateSource {
    School,
    Map,
}

#[derive(Debug)]
pub struct HistoryError;

impl std::fmt::Display for HistoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("无法保存坐标历史记录。")
    }
}
impl std::error::Error for HistoryError {}

pub trait CoordinateHistoryStore: Send + Sync {
    fn load_latest(&self, building: &str) -> Option<Coordinates>;
    fn record(
        &self,
        building: &str,
        coords: Coordinates,
        source: CoordinateSource,
    ) -> Result<(), HistoryError>;
}

pub struct FileCoordinateHistoryStore {
    path: PathBuf,
}

#[derive(Serialize)]
struct Entry {
    building_key: String,
    latitude: f64,
    longitude: f64,
    source: CoordinateSource,
    recorded_at: String,
}

impl Entry {
    fn parse(value: &Value, version: u64) -> Option<Self> {
        let key = value["building_key"].as_str()?;
        let recorded_at = value["recorded_at"].as_str()?;
        if key.chars().count() != 64 || recorded_at.trim().is_empty() {
            return None;
        }
        let source = match value["source"].as_str()? {
            "school" => CoordinateSource::School,
            "map" if version == 2 => CoordinateSource::Map,
            _ => return None,
        };
        Some(Self {
            building_key: key.to_owned(),
            latitude: parse_coordinate(&value["latitude"], -90.0, 90.0).ok()?,
            longitude: parse_coordinate(&value["longitude"], -180.0, 180.0).ok()?,
            source,
            recorded_at: recorded_at.to_owned(),
        })
    }
}

#[derive(Serialize)]
struct History {
    version: u64,
    entries: Vec<Entry>,
}

fn building_key(building: &str) -> String {
    format!("{:x}", Sha256::digest(building.trim().as_bytes()))
}

fn private_file(path: &Path) -> io::Result<File> {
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
        // FILE_FLAG_OPEN_REPARSE_POINT opens the link itself.
        options.custom_flags(0x0020_0000);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    Ok(file)
}

// JSON floats in exponent notation use a sign and at least two exponent digits in Python.
struct PythonJson;
impl serde_json::ser::Formatter for PythonJson {
    fn write_f64<W: ?Sized + Write>(&mut self, out: &mut W, value: f64) -> io::Result<()> {
        if value != 0.0 && value.abs() < 0.0001 {
            let scientific = format!("{value:e}");
            let (mantissa, exponent) = scientific.split_once('e').expect("LowerExp includes e");
            let exponent: i32 = exponent.parse().expect("LowerExp emits a signed integer");
            write!(out, "{mantissa}e{exponent:+03}")
        } else {
            serde_json::ser::Formatter::write_f64(
                &mut serde_json::ser::CompactFormatter,
                out,
                value,
            )
        }
    }
}

impl FileCoordinateHistoryStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    fn entries(input: File) -> Option<Vec<Entry>> {
        let payload: Value = serde_json::from_reader(io::BufReader::new(input)).ok()?;
        let version = payload["version"].as_u64()?;
        if !matches!(version, 1 | 2) {
            return None;
        }
        let mut entries: Vec<_> = payload["entries"]
            .as_array()?
            .iter()
            .rev()
            .filter_map(|v| Entry::parse(v, version))
            .take(LIMIT)
            .collect();
        entries.reverse();
        Some(entries)
    }

    fn save(
        &self,
        building: &str,
        coords: Coordinates,
        source: CoordinateSource,
    ) -> io::Result<()> {
        let parent = self
            .path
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
        dirs.create(parent)?;
        let mut entries = match private_file(&self.path) {
            Ok(file) => Self::entries(file).unwrap_or_default(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        if entries.len() == LIMIT {
            entries.remove(0);
        }
        entries.push(Entry {
            building_key: building_key(building),
            latitude: coords.latitude,
            longitude: coords.longitude,
            source,
            recorded_at: now_shanghai().to_rfc3339_opts(SecondsFormat::Secs, false),
        });
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            tmp.as_file()
                .set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        let mut writer = serde_json::Serializer::with_formatter(&mut tmp, PythonJson);
        History {
            version: 2,
            entries,
        }
        .serialize(&mut writer)?;
        tmp.write_all(if cfg!(windows) { b"\r\n" } else { b"\n" })?;
        tmp.as_file().sync_all()?;
        tmp.persist(&self.path)?;
        Ok(())
    }
}

impl CoordinateHistoryStore for FileCoordinateHistoryStore {
    fn load_latest(&self, building: &str) -> Option<Coordinates> {
        if building.trim().is_empty() {
            return None;
        }
        let key = building_key(building);
        let (_, bounds, _) = build_dormitory_queries(building.trim());
        Self::entries(private_file(&self.path).ok()?)?
            .into_iter()
            .rev()
            .find(|e| e.building_key == key && bounds.contains(e.latitude, e.longitude))
            .map(|e| Coordinates {
                latitude: e.latitude,
                longitude: e.longitude,
            })
    }

    fn record(
        &self,
        building: &str,
        coords: Coordinates,
        source: CoordinateSource,
    ) -> Result<(), HistoryError> {
        if building.trim().is_empty()
            || !(-90.0..=90.0).contains(&coords.latitude)
            || !(-180.0..=180.0).contains(&coords.longitude)
        {
            return Err(HistoryError);
        }
        self.save(building, coords, source)
            .map_err(|_| HistoryError)
    }
}
