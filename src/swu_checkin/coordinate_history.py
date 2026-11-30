"""Atomic local coordinate history log and third-tier fallback store."""

from __future__ import annotations

import hashlib
import json
import os
import sys
import tempfile
from collections.abc import Mapping
from pathlib import Path
from typing import Protocol, cast

from .api_models import ApiSchemaError, parse_coordinate
from .geocoding import Coordinates, build_dormitory_queries
from .time_utils import now_shanghai

_HISTORY_VERSION = 2
_MAX_HISTORY_ENTRIES = 30
_ALLOWED_SOURCES = frozenset({"school", "map"})


class CoordinateHistoryStoreProtocol(Protocol):
    def load_latest(self, building: str) -> Coordinates | None: ...

    def record(self, building: str, coordinates: Coordinates, *, source: str) -> None: ...


def _default_history_path() -> Path:
    explicit = os.getenv("SWUDK_COORD_HISTORY_FILE")
    if explicit:
        return Path(explicit).expanduser()
    status_file = os.getenv("SWUDK_STATUS_FILE")
    if status_file:
        return Path(status_file).expanduser().parent / "coordinate-history.json"
    if sys.platform == "win32":
        local_app_data = os.getenv("LOCALAPPDATA")
        if local_app_data:
            return Path(local_app_data) / "SWUCheckin" / "coordinate-history.json"
        return Path.home() / "AppData" / "Local" / "SWUCheckin" / "coordinate-history.json"
    cache_home = os.getenv("XDG_CACHE_HOME")
    root = Path(cache_home).expanduser() if cache_home else Path.home() / ".cache"
    return root / "swu-checkin" / "coordinate-history.json"


def _building_key(building: str) -> str:
    cleaned = building.strip() if isinstance(building, str) else ""
    if not cleaned:
        raise ValueError("building is required")
    return hashlib.sha256(cleaned.encode("utf-8")).hexdigest()


class CoordinateHistoryStore:
    """Persist validated dormitory coordinates without storing raw building names."""

    def __init__(self, path: Path | None = None) -> None:
        self.path = path or _default_history_path()

    def _read_entries(self) -> list[dict[str, object]]:
        if not self.path.exists():
            return []
        if self.path.is_symlink():
            return []
        if sys.platform != "win32" and self.path.stat().st_mode & 0o077:
            return []
        try:
            payload: object = json.loads(self.path.read_text(encoding="utf-8"))
        except (OSError, UnicodeError, ValueError, json.JSONDecodeError):
            return []
        if not isinstance(payload, dict) or payload.get("version") not in (1, _HISTORY_VERSION):
            return []
        raw_entries = payload.get("entries")
        if not isinstance(raw_entries, list):
            return []

        valid_entries: list[dict[str, object]] = []
        for raw in raw_entries:
            if not isinstance(raw, dict):
                continue
            item = cast("Mapping[str, object]", raw)
            b_key = item.get("building_key")
            source = item.get("source")
            recorded_at = item.get("recorded_at")
            if (
                not isinstance(b_key, str)
                or len(b_key) != 64
                or not isinstance(source, str)
                or source not in _ALLOWED_SOURCES
                or (payload["version"] == 1 and source != "school")
                or not isinstance(recorded_at, str)
                or not recorded_at.strip()
            ):
                continue
            try:
                lat = parse_coordinate(item.get("latitude"), name="latitude", minimum=-90, maximum=90)
                lon = parse_coordinate(item.get("longitude"), name="longitude", minimum=-180, maximum=180)
            except ApiSchemaError:
                continue
            valid_entries.append(
                {
                    "building_key": b_key,
                    "latitude": lat,
                    "longitude": lon,
                    "source": source,
                    "recorded_at": recorded_at,
                }
            )
        return valid_entries[-_MAX_HISTORY_ENTRIES:]

    def load_latest(self, building: str) -> Coordinates | None:
        cleaned = building.strip() if isinstance(building, str) else ""
        if not cleaned:
            return None
        key = _building_key(cleaned)
        _, bounds, _ = build_dormitory_queries(cleaned)
        for entry in reversed(self._read_entries()):
            if entry.get("building_key") != key:
                continue
            try:
                lat = parse_coordinate(entry.get("latitude"), name="latitude", minimum=-90, maximum=90)
                lon = parse_coordinate(entry.get("longitude"), name="longitude", minimum=-180, maximum=180)
            except ApiSchemaError:
                continue
            if bounds.contains(lat, lon):
                return Coordinates(latitude=lat, longitude=lon)
        return None

    def record(self, building: str, coordinates: Coordinates, *, source: str) -> None:
        cleaned = building.strip() if isinstance(building, str) else ""
        if not cleaned or source not in _ALLOWED_SOURCES:
            raise ValueError("invalid coordinate history entry")
        lat = parse_coordinate(coordinates.latitude, name="latitude", minimum=-90, maximum=90)
        lon = parse_coordinate(coordinates.longitude, name="longitude", minimum=-180, maximum=180)
        key = _building_key(cleaned)

        if self.path.is_symlink():
            raise OSError("coordinate history path must not be a symbolic link")

        entries = self._read_entries()
        entries.append(
            {
                "building_key": key,
                "latitude": lat,
                "longitude": lon,
                "source": source,
                "recorded_at": now_shanghai().isoformat(timespec="seconds"),
            }
        )
        entries = entries[-_MAX_HISTORY_ENTRIES:]
        payload = {"version": _HISTORY_VERSION, "entries": entries}

        self.path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        descriptor, temporary_name = tempfile.mkstemp(prefix=".coord-history.", dir=self.path.parent, text=True)
        try:
            if sys.platform != "win32":
                os.fchmod(descriptor, 0o600)
            with os.fdopen(descriptor, "w", encoding="utf-8") as handle:
                json.dump(payload, handle, ensure_ascii=False, separators=(",", ":"))
                handle.write("\n")
                handle.flush()
                os.fsync(handle.fileno())
            os.replace(temporary_name, self.path)
        except BaseException:
            try:
                os.unlink(temporary_name)
            except FileNotFoundError:
                pass
            raise
