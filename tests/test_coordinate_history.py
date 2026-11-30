import json
from pathlib import Path
from unittest.mock import Mock

import pytest
import requests

from swu_checkin.api_models import DormitoryInfo, DormitorySchemaError
from swu_checkin.client import SwuClient
from swu_checkin.coordinate_history import CoordinateHistoryStore
from swu_checkin.geocoding import Coordinates


def _json_response(payload: object, *, status_code: int = 200) -> Mock:
    response = Mock()
    response.status_code = status_code
    response.raise_for_status.return_value = None
    response.json.return_value = payload
    return response


def test_school_coordinates_record_to_history_without_calling_map(tmp_path: Path):
    history_path = tmp_path / "coordinate-history.json"
    store = CoordinateHistoryStore(history_path)
    session = Mock()
    session.post.return_value = _json_response(
        {
            "data": {
                "columnList": [
                    {"prop": "qddz", "latitude": 29.8215, "longitude": 106.4255},
                    {"prop": "qsqddd", "value": "西南大学橘园1舍"},
                    {"prop": "qdbj", "value": "101"},
                ]
            }
        }
    )
    resolver = Mock()
    client = SwuClient("token", session=session, coordinate_resolver=resolver, coordinate_history=store)

    info = client.get_dormitory_info()

    assert info == DormitoryInfo(latitude=29.8215, longitude=106.4255, building="西南大学橘园1舍", room="101")
    resolver.assert_not_called()
    saved = json.loads(history_path.read_text(encoding="utf-8"))
    assert saved["version"] == 2
    assert len(saved["entries"]) == 1
    assert saved["entries"][0]["source"] == "school"
    assert saved["entries"][0]["latitude"] == 29.8215
    assert saved["entries"][0]["longitude"] == 106.4255
    assert "橘园" not in history_path.read_text(encoding="utf-8")


def test_map_fallback_records_to_history_and_third_tier_reuses_it_on_map_failure(tmp_path: Path):
    history_path = tmp_path / "coordinate-history.json"
    store = CoordinateHistoryStore(history_path)
    session = Mock()
    missing_coords_payload = {
        "data": {
            "columnList": [
                {"prop": "qsqddd", "value": "西南大学橘园1舍"},
                {"prop": "qdbj", "value": "101"},
            ]
        }
    }
    session.post.return_value = _json_response(missing_coords_payload)

    # First run: map fallback succeeds and records "map"
    map_resolver = Mock(return_value=Coordinates(latitude=29.8241, longitude=106.4281))
    client_1 = SwuClient("token", session=session, coordinate_resolver=map_resolver, coordinate_history=store)
    info_1 = client_1.get_dormitory_info()
    assert info_1 == DormitoryInfo(latitude=29.8241, longitude=106.4281, building="西南大学橘园1舍", room="101")

    # Second run: map fallback fails, third-tier history fallback succeeds without overwriting the provenance
    failing_resolver = Mock(side_effect=DormitorySchemaError("map unavailable"))
    client_2 = SwuClient("token", session=session, coordinate_resolver=failing_resolver, coordinate_history=store)
    info_2 = client_2.get_dormitory_info()
    assert info_2 == DormitoryInfo(latitude=29.8241, longitude=106.4281, building="西南大学橘园1舍", room="101")

    saved = json.loads(history_path.read_text(encoding="utf-8"))
    assert [entry["source"] for entry in saved["entries"]] == ["map"]


def test_third_tier_recovers_from_map_network_exception(tmp_path: Path):
    store = CoordinateHistoryStore(tmp_path / "coordinate-history.json")
    store.record("西南大学橘园1舍", Coordinates(latitude=29.8241, longitude=106.4281), source="map")

    session = Mock()
    session.post.return_value = _json_response(
        {
            "data": {
                "columnList": [
                    {"prop": "qsqddd", "value": "西南大学橘园1舍"},
                    {"prop": "qdbj", "value": "101"},
                ]
            }
        }
    )
    failing_resolver = Mock(side_effect=requests.Timeout("nominatim timeout"))
    client = SwuClient("token", session=session, coordinate_resolver=failing_resolver, coordinate_history=store)

    info = client.get_dormitory_info()
    assert info == DormitoryInfo(latitude=29.8241, longitude=106.4281, building="西南大学橘园1舍", room="101")


def test_third_tier_never_reuses_different_building_coordinates(tmp_path: Path):
    store = CoordinateHistoryStore(tmp_path / "coordinate-history.json")
    store.record("西南大学橘园1舍", Coordinates(latitude=29.8241, longitude=106.4281), source="school")

    session = Mock()
    session.post.return_value = _json_response(
        {
            "data": {
                "columnList": [
                    {"prop": "qsqddd", "value": "西南大学李园2舍"},
                    {"prop": "qdbj", "value": "202"},
                ]
            }
        }
    )
    failing_resolver = Mock(side_effect=DormitorySchemaError("map unavailable"))
    client = SwuClient("token", session=session, coordinate_resolver=failing_resolver, coordinate_history=store)

    with pytest.raises(DormitorySchemaError):
        client.get_dormitory_info()


def test_ambiguous_school_payload_never_uses_history_fallback(tmp_path: Path):
    store = CoordinateHistoryStore(tmp_path / "coordinate-history.json")
    store.record("西南大学橘园1舍", Coordinates(latitude=29.8241, longitude=106.4281), source="school")

    session = Mock()
    session.post.return_value = _json_response(
        {
            "data": {
                "columnList": [
                    {"prop": "qddz", "latitude": 29.821, "longitude": 106.425},
                    {"prop": "qddz", "latitude": 29.822, "longitude": 106.426},
                    {"prop": "qsqddd", "value": "西南大学橘园1舍"},
                    {"prop": "qdbj", "value": "101"},
                ]
            }
        }
    )
    client = SwuClient("token", session=session, coordinate_resolver=Mock(), coordinate_history=store)

    with pytest.raises(DormitorySchemaError):
        client.get_dormitory_info()


def test_history_store_rejects_out_of_bounds_corrupt_json_and_caps_at_30(tmp_path: Path):
    history_path = tmp_path / "coordinate-history.json"
    store = CoordinateHistoryStore(history_path)

    # Corrupt JSON fails closed
    history_path.write_text("{corrupt", encoding="utf-8")
    assert store.load_latest("西南大学橘园1舍") is None

    # Out-of-bounds coordinates are ignored
    store.record("西南大学橘园1舍", Coordinates(latitude=35.0, longitude=110.0), source="school")
    assert store.load_latest("西南大学橘园1舍") is None

    # Rolling cap of 30 entries
    for idx in range(35):
        store.record("西南大学橘园1舍", Coordinates(latitude=29.82 + idx * 0.0001, longitude=106.425), source="map")
    saved = json.loads(history_path.read_text(encoding="utf-8"))
    assert len(saved["entries"]) == 30
    latest = store.load_latest("西南大学橘园1舍")
    assert latest is not None
    assert latest.latitude == pytest.approx(29.82 + 34 * 0.0001)


def test_history_store_uses_status_file_directory_by_default(monkeypatch: pytest.MonkeyPatch, tmp_path: Path):
    status_file = tmp_path / "state" / "status.json"
    monkeypatch.delenv("SWUDK_COORD_HISTORY_FILE", raising=False)
    monkeypatch.setenv("SWUDK_STATUS_FILE", str(status_file))

    store = CoordinateHistoryStore()
    assert store.path == status_file.parent / "coordinate-history.json"


def test_legacy_cache_preserves_school_and_drops_unverified_sources_on_upgrade(tmp_path):
    path = tmp_path / "history.json"
    store = CoordinateHistoryStore(path)
    building = "西南大学橘园1舍"
    school = Coordinates(29.821, 106.425)
    store.record(building, school, source="school")
    payload = json.loads(path.read_text(encoding="utf-8"))
    entry = payload["entries"][0]
    payload["version"] = 1
    payload["entries"].extend(dict(entry, source=source, latitude=29.83) for source in ("map", "history"))
    path.write_text(json.dumps(payload), encoding="utf-8")
    assert store.load_latest(building) == school
    verified_map = Coordinates(29.824, 106.428)
    store.record(building, verified_map, source="map")
    assert store.load_latest(building) == verified_map
    upgraded = json.loads(path.read_text(encoding="utf-8"))
    assert upgraded["version"] == 2
    assert [e["source"] for e in upgraded["entries"]] == ["school", "map"]
