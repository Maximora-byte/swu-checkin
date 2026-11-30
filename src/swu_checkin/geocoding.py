"""Map geocoding fallback when the school dormitory API omits coordinates."""

from __future__ import annotations

import math
import os
import re
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from importlib.metadata import PackageNotFoundError, version
from typing import cast

import requests

from .api_models import ApiSchemaError, DormitorySchemaError, parse_coordinate

AMAP_GEOCODE_URL = "https://restapi.amap.com/v3/geocode/geo"
NOMINATIM_SEARCH_URL = "https://nominatim.openstreetmap.org/search"

_CN_DIGITS = "零一二三四五六七八九"
_CN_DIGIT_MAP = {ch: idx for idx, ch in enumerate(_CN_DIGITS)}
_CAMPUS_PREFIX_PATTERN = re.compile(r"^.*(?:西南大学(?:荣昌校区|北碚校区)?|荣昌校区|北碚校区|天生路\d*号)")
_DORM_PATTERN = re.compile(r"([\u4e00-\u9fff]{1,3}园)(\d+|[零一二三四五六七八九十百]+)(舍|栋|号|楼)?")

_GCJ_A = 6378245.0
_GCJ_EE = 0.00669342162296594323


def _user_agent() -> str:
    try:
        pkg_version = version("swu-checkin")
    except PackageNotFoundError:
        pkg_version = "2.4.1"
    return f"swu-checkin/{pkg_version}"


@dataclass(frozen=True)
class Coordinates:
    latitude: float
    longitude: float


@dataclass(frozen=True)
class CampusBounds:
    name: str
    district: str
    min_lat: float
    max_lat: float
    min_lon: float
    max_lon: float
    viewbox: str

    def contains(self, latitude: float, longitude: float) -> bool:
        return self.min_lat <= latitude <= self.max_lat and self.min_lon <= longitude <= self.max_lon


BEIBEI_CAMPUS = CampusBounds(
    name="beibei",
    district="北碚",
    min_lat=29.78,
    max_lat=29.86,
    min_lon=106.38,
    max_lon=106.47,
    viewbox="106.38,29.86,106.47,29.78",
)

RONGCHANG_CAMPUS = CampusBounds(
    name="rongchang",
    district="荣昌",
    min_lat=29.37,
    max_lat=29.44,
    min_lon=105.55,
    max_lon=105.63,
    viewbox="105.55,29.44,105.63,29.37",
)


def _transform_lat(x: float, y: float) -> float:
    ret = -100.0 + 2.0 * x + 3.0 * y + 0.2 * y * y + 0.1 * x * y + 0.2 * math.sqrt(abs(x))
    ret += (20.0 * math.sin(6.0 * x * math.pi) + 20.0 * math.sin(2.0 * x * math.pi)) * 2.0 / 3.0
    ret += (20.0 * math.sin(y * math.pi) + 40.0 * math.sin(y / 3.0 * math.pi)) * 2.0 / 3.0
    ret += (160.0 * math.sin(y / 12.0 * math.pi) + 320.0 * math.sin(y * math.pi / 30.0)) * 2.0 / 3.0
    return ret


def _transform_lon(x: float, y: float) -> float:
    ret = 300.0 + x + 2.0 * y + 0.1 * x * x + 0.1 * x * y + 0.1 * math.sqrt(abs(x))
    ret += (20.0 * math.sin(6.0 * x * math.pi) + 20.0 * math.sin(2.0 * x * math.pi)) * 2.0 / 3.0
    ret += (20.0 * math.sin(x * math.pi) + 40.0 * math.sin(x / 3.0 * math.pi)) * 2.0 / 3.0
    ret += (150.0 * math.sin(x / 12.0 * math.pi) + 300.0 * math.sin(x / 30.0 * math.pi)) * 2.0 / 3.0
    return ret


def wgs84_to_gcj02(latitude: float, longitude: float) -> Coordinates:
    """Convert WGS-84 coordinates (OSM) to GCJ-02 (Amap/DingTalk)."""

    lat = parse_coordinate(latitude, name="latitude", minimum=-90, maximum=90)
    lon = parse_coordinate(longitude, name="longitude", minimum=-180, maximum=180)
    dlat = _transform_lat(lon - 105.0, lat - 35.0)
    dlon = _transform_lon(lon - 105.0, lat - 35.0)
    radlat = lat / 180.0 * math.pi
    magic = math.sin(radlat)
    magic = 1.0 - _GCJ_EE * magic * magic
    sqrtmagic = math.sqrt(magic)
    dlat = (dlat * 180.0) / ((_GCJ_A * (1.0 - _GCJ_EE)) / (magic * sqrtmagic) * math.pi)
    dlon = (dlon * 180.0) / (_GCJ_A / sqrtmagic * math.cos(radlat) * math.pi)
    return Coordinates(
        latitude=parse_coordinate(lat + dlat, name="latitude", minimum=-90, maximum=90),
        longitude=parse_coordinate(lon + dlon, name="longitude", minimum=-180, maximum=180),
    )


def _int_to_chinese(number: int) -> str:
    if number < 10:
        return _CN_DIGITS[number]
    if number == 10:
        return "十"
    if number < 20:
        return f"十{_CN_DIGITS[number % 10]}"
    tens, ones = divmod(number, 10)
    return f"{_CN_DIGITS[tens]}十{_CN_DIGITS[ones] if ones else ''}"


def _chinese_to_int(text: str) -> int | None:
    if text in _CN_DIGIT_MAP:
        return _CN_DIGIT_MAP[text]
    if text == "十":
        return 10
    if "十" in text:
        parts = text.split("十")
        if len(parts) != 2:
            return None
        tens_str, ones_str = parts
        tens = 1 if not tens_str else _CN_DIGIT_MAP.get(tens_str)
        ones = 0 if not ones_str else _CN_DIGIT_MAP.get(ones_str)
        if tens is None or ones is None:
            return None
        return tens * 10 + ones
    return None


def build_dormitory_queries(building: str) -> tuple[list[str], CampusBounds, tuple[str, ...]]:
    """Build prioritized geocoding queries, campus bounds, and exact dorm tokens."""

    cleaned = building.strip()
    bounds = RONGCHANG_CAMPUS if "荣昌" in cleaned else BEIBEI_CAMPUS
    queries: list[str] = []
    tokens: list[str] = []

    dorm_candidate = _CAMPUS_PREFIX_PATTERN.sub("", cleaned)
    match = _DORM_PATTERN.search(dorm_candidate) or _DORM_PATTERN.search(cleaned)
    if match:
        yuan, num_token, suffix = match.group(1), match.group(2), match.group(3) or ""
        number: int | None
        if num_token.isdigit():
            number = int(num_token)
        else:
            number = _chinese_to_int(num_token)

        if number is not None and 0 < number < 100:
            cn_form = f"{yuan}{_int_to_chinese(number)}{suffix}"
            ar_form = f"{yuan}{number}{suffix}"
            tokens.extend([cn_form, ar_form])
            queries.extend([f"{bounds.district} {cn_form}", f"{bounds.district} {ar_form}"])
        else:
            raw_form = f"{yuan}{num_token}{suffix}"
            tokens.append(raw_form)
            queries.append(f"{bounds.district} {raw_form}")

    if cleaned:
        queries.append(cleaned)

    deduped_queries = list(dict.fromkeys(queries))
    deduped_tokens = tuple(dict.fromkeys(tokens))
    return deduped_queries, bounds, deduped_tokens


def _distance_meters(a: Coordinates, b: Coordinates) -> float:
    lat_m = (a.latitude - b.latitude) * 111_000.0
    lon_m = (a.longitude - b.longitude) * 111_000.0 * math.cos(math.radians((a.latitude + b.latitude) / 2.0))
    return math.hypot(lat_m, lon_m)


def _select_nominatim_candidate(
    items: Sequence[object],
    bounds: CampusBounds,
    tokens: tuple[str, ...],
) -> Coordinates | None:
    valid: list[tuple[Coordinates, str]] = []
    for raw_item in items:
        if not isinstance(raw_item, dict):
            continue
        item = cast("Mapping[str, object]", raw_item)
        try:
            lat = parse_coordinate(item.get("lat"), name="latitude", minimum=-90, maximum=90)
            lon = parse_coordinate(item.get("lon"), name="longitude", minimum=-180, maximum=180)
        except ApiSchemaError:
            continue
        if not bounds.contains(lat, lon):
            continue
        label = f"{item.get('name') or ''} {item.get('display_name') or ''}"
        valid.append((Coordinates(latitude=lat, longitude=lon), label))

    if not valid:
        return None
    if len(valid) == 1:
        return valid[0][0]

    if tokens:
        matched = [coord for coord, label in valid if any(token in label for token in tokens)]
        if len(matched) == 1:
            return matched[0]
        if len(matched) > 1 and all(_distance_meters(matched[0], other) <= 150.0 for other in matched[1:]):
            return matched[0]

    return None


def _resolve_via_amap(
    building: str,
    bounds: CampusBounds,
    timeout: int,
    session: requests.Session,
    api_key: str,
) -> Coordinates | None:
    try:
        response = session.get(
            AMAP_GEOCODE_URL,
            params={"key": api_key, "address": building, "city": "重庆"},
            timeout=timeout,
            allow_redirects=False,
        )
        if response.status_code in range(300, 400):
            return None
        response.raise_for_status()
        payload: object = response.json()
    except (requests.RequestException, ValueError):
        return None

    if not isinstance(payload, dict) or str(payload.get("status", "")) != "1":
        return None
    geocodes = payload.get("geocodes")
    if not isinstance(geocodes, list) or not geocodes:
        return None
    first = geocodes[0]
    if not isinstance(first, dict):
        return None
    location = first.get("location")
    if not isinstance(location, str) or "," not in location:
        return None
    lon_str, lat_str = location.split(",", 1)
    try:
        lat = parse_coordinate(lat_str.strip(), name="latitude", minimum=-90, maximum=90)
        lon = parse_coordinate(lon_str.strip(), name="longitude", minimum=-180, maximum=180)
    except ApiSchemaError:
        return None
    if not bounds.contains(lat, lon):
        return None
    return Coordinates(latitude=lat, longitude=lon)


def _resolve_via_nominatim(
    queries: Sequence[str],
    bounds: CampusBounds,
    tokens: tuple[str, ...],
    timeout: int,
    session: requests.Session,
) -> Coordinates | None:
    headers = {"User-Agent": _user_agent()}
    for query in queries:
        try:
            response = session.get(
                NOMINATIM_SEARCH_URL,
                params={
                    "q": query,
                    "format": "jsonv2",
                    "limit": "5",
                    "countrycodes": "cn",
                    "viewbox": bounds.viewbox,
                    "bounded": "1",
                },
                headers=headers,
                timeout=timeout,
                allow_redirects=False,
            )
            if response.status_code in range(300, 400):
                continue
            response.raise_for_status()
            payload: object = response.json()
        except (requests.RequestException, ValueError):
            continue

        if not isinstance(payload, list):
            continue
        selected = _select_nominatim_candidate(payload, bounds, tokens)
        if selected is not None:
            return wgs84_to_gcj02(selected.latitude, selected.longitude)
    return None


def resolve_dormitory_coordinates(
    building: str,
    timeout: int = 10,
    *,
    session: requests.Session | None = None,
    amap_api_key: str | None = None,
) -> Coordinates:
    """Resolve dormitory coordinates via optional Amap or zero-config Nominatim."""

    cleaned = building.strip() if isinstance(building, str) else ""
    if not cleaned:
        raise DormitorySchemaError("dormitory coordinates could not be resolved from map fallback")

    queries, bounds, tokens = build_dormitory_queries(cleaned)
    http_session = session or requests.Session()
    resolved_key = (amap_api_key if amap_api_key is not None else os.environ.get("SWUDK_AMAP_KEY", "")).strip()

    if resolved_key:
        amap_coords = _resolve_via_amap(cleaned, bounds, timeout, http_session, resolved_key)
        if amap_coords is not None:
            return amap_coords

    nominatim_coords = _resolve_via_nominatim(queries, bounds, tokens, timeout, http_session)
    if nominatim_coords is not None:
        return nominatim_coords

    raise DormitorySchemaError("dormitory coordinates could not be resolved from map fallback")
