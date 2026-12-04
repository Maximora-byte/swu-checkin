from pathlib import Path
from unittest.mock import Mock

import pytest
import requests

from swu_checkin.api_models import DormitoryInfo, DormitorySchemaError
from swu_checkin.client import SwuClient
from swu_checkin.geocoding import (
    AMAP_GEOCODE_URL,
    BEIBEI_CAMPUS,
    NOMINATIM_SEARCH_URL,
    RONGCHANG_CAMPUS,
    Coordinates,
    build_dormitory_queries,
    resolve_dormitory_coordinates,
    wgs84_to_gcj02,
)


def _json_response(payload: object, *, status_code: int = 200) -> Mock:
    response = Mock()
    response.status_code = status_code
    response.raise_for_status.return_value = None
    response.json.return_value = payload
    return response


def test_school_coordinates_win_without_calling_map_fallback(monkeypatch: pytest.MonkeyPatch, tmp_path: Path):
    monkeypatch.setenv("SWUDK_COORD_HISTORY_FILE", str(tmp_path / "coord-history.json"))
    session = Mock()
    session.post.return_value = _json_response(
        {
            "data": {
                "columnList": [
                    {"prop": "qddz", "latitude": 29.821, "longitude": 106.425},
                    {"prop": "qsqddd", "value": "西南大学橘园1舍"},
                    {"prop": "qdbj", "value": "101"},
                ]
            }
        }
    )
    resolver = Mock()
    client = SwuClient("token", session=session, coordinate_resolver=resolver)

    info = client.get_dormitory_info()

    assert info == DormitoryInfo(latitude=29.821, longitude=106.425, building="西南大学橘园1舍", room="101")
    resolver.assert_not_called()


def test_missing_school_coordinates_falls_back_to_map_resolver(monkeypatch: pytest.MonkeyPatch, tmp_path: Path):
    monkeypatch.setenv("SWUDK_COORD_HISTORY_FILE", str(tmp_path / "coord-history.json"))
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
    resolver = Mock(return_value=Coordinates(latitude=29.824, longitude=106.428))
    client = SwuClient("token", timeout=12, session=session, coordinate_resolver=resolver)

    info = client.get_dormitory_info()

    assert info == DormitoryInfo(latitude=29.824, longitude=106.428, building="西南大学橘园1舍", room="101")
    resolver.assert_called_once_with("西南大学橘园1舍", 12)


@pytest.mark.parametrize(
    "column_list",
    [
        [],
        [{"prop": "qsqddd", "value": "西南大学橘园1舍"}],
        [{"prop": "qdbj", "value": "101"}],
        [
            {"prop": "qddz", "latitude": 29.821, "longitude": 106.425},
            {"prop": "qddz", "latitude": 29.822, "longitude": 106.426},
            {"prop": "qsqddd", "value": "西南大学橘园1舍"},
            {"prop": "qdbj", "value": "101"},
        ],
        [
            {"prop": "qddz", "latitude": "invalid", "longitude": 106.425},
            {"prop": "qsqddd", "value": "西南大学橘园1舍"},
            {"prop": "qdbj", "value": "101"},
        ],
    ],
)
def test_invalid_or_ambiguous_school_payload_does_not_use_map_fallback(column_list: list[dict[str, object]]):
    session = Mock()
    session.post.return_value = _json_response({"data": {"columnList": column_list}})
    resolver = Mock()
    client = SwuClient("token", session=session, coordinate_resolver=resolver)

    with pytest.raises(DormitorySchemaError):
        client.get_dormitory_info()

    resolver.assert_not_called()


def test_wgs84_to_gcj02_applies_expected_offset_for_beibei():
    converted = wgs84_to_gcj02(29.821, 106.425)

    assert 29.81 < converted.latitude < 29.83
    assert 106.42 < converted.longitude < 106.44
    assert converted != Coordinates(29.821, 106.425)


def test_build_dormitory_queries_normalizes_numerals_and_campus():
    queries, bounds, tokens = build_dormitory_queries("重庆市北碚区天生路2号西南大学橘园12舍")
    assert bounds is BEIBEI_CAMPUS
    assert tokens == ("橘园十二舍", "橘园12舍")
    assert queries == [
        "北碚 橘园十二舍",
        "北碚 橘园12舍",
        "重庆市北碚区天生路2号西南大学橘园12舍",
    ]

    rc_queries, rc_bounds, rc_tokens = build_dormitory_queries("西南大学荣昌校区竹园一舍")
    assert rc_bounds is RONGCHANG_CAMPUS
    assert rc_tokens == ("竹园一舍", "竹园1舍")
    assert rc_queries[0] == "荣昌 竹园一舍"


def test_nominatim_single_in_bounds_match_converts_to_gcj02():
    session = Mock()
    session.get.return_value = _json_response(
        [{"lat": "29.8210", "lon": "106.4250", "category": "building", "name": "橘园一舍"}]
    )

    coords = resolve_dormitory_coordinates("西南大学橘园1舍", timeout=7, session=session, amap_api_key="")

    expected = wgs84_to_gcj02(29.8210, 106.4250)
    assert coords == expected
    session.get.assert_called_once()
    assert session.get.call_args.args[0] == NOMINATIM_SEARCH_URL
    assert session.get.call_args.kwargs["allow_redirects"] is False
    assert session.get.call_args.kwargs["timeout"] == 7


def test_nominatim_disambiguates_multiple_results_by_exact_dorm_token():
    session = Mock()
    session.get.return_value = _json_response(
        [
            {"lat": "29.8200", "lon": "106.4200", "category": "building", "name": "橘园二舍"},
            {"lat": "29.8215", "lon": "106.4255", "category": "building", "name": "橘园一舍"},
        ]
    )

    coords = resolve_dormitory_coordinates("西南大学橘园1舍", session=session, amap_api_key="")

    assert coords == wgs84_to_gcj02(29.8215, 106.4255)


def test_nominatim_rejects_ambiguous_distant_matches_and_out_of_bounds():
    session = Mock()
    session.get.return_value = _json_response(
        [
            {"lat": "29.8200", "lon": "106.4200", "category": "building", "name": "橘园"},
            {"lat": "29.8300", "lon": "106.4300", "category": "building", "name": "橘园"},
            {"lat": "30.5000", "lon": "106.4250", "category": "building", "name": "橘园一舍"},
        ]
    )

    with pytest.raises(DormitorySchemaError):
        resolve_dormitory_coordinates("西南大学橘园1舍", session=session, amap_api_key="")


def test_nominatim_rejects_redirects():
    session = Mock()
    session.get.return_value = _json_response([], status_code=302)

    with pytest.raises(DormitorySchemaError):
        resolve_dormitory_coordinates("西南大学橘园1舍", session=session, amap_api_key="")


def test_amap_provider_used_when_key_configured_and_falls_back_on_error(monkeypatch: pytest.MonkeyPatch):
    monkeypatch.setenv("SWUDK_AMAP_KEY", "secret-amap-key")
    session = Mock()
    session.get.return_value = _json_response(
        {
            "status": "1",
            "geocodes": [
                {
                    "location": "106.4280,29.8240",
                    "level": "兴趣点",
                    "district": "北碚区",
                    "formatted_address": "重庆市北碚区西南大学橘园一舍",
                }
            ],
        }
    )

    coords = resolve_dormitory_coordinates("西南大学橘园1舍", session=session)

    assert coords == Coordinates(latitude=29.8240, longitude=106.4280)
    assert session.get.call_args.args[0] == AMAP_GEOCODE_URL
    assert session.get.call_args.kwargs["allow_redirects"] is False

    # Amap failure falls back to Nominatim without leaking key/building
    session.reset_mock()
    session.get.side_effect = [
        requests.Timeout("amap timeout"),
        _json_response([{"lat": "29.8210", "lon": "106.4250", "category": "building", "name": "橘园一舍"}]),
    ]
    fallback_coords = resolve_dormitory_coordinates("西南大学橘园1舍", session=session)
    assert fallback_coords == wgs84_to_gcj02(29.8210, 106.4250)


def test_geocoding_exceptions_never_leak_building_or_key(monkeypatch: pytest.MonkeyPatch):
    secret_building = "敏感宿舍楼栋999号"
    secret_key = "amap-secret-key-xyz"
    monkeypatch.setenv("SWUDK_AMAP_KEY", secret_key)
    session = Mock()
    session.get.side_effect = requests.ConnectionError(f"failed for {secret_building} key={secret_key}")

    with pytest.raises(DormitorySchemaError) as caught:
        resolve_dormitory_coordinates(secret_building, session=session)

    msg = str(caught.value)
    assert secret_building not in msg
    assert secret_key not in msg


@pytest.mark.parametrize(
    ("name", "category", "display"),
    [
        ("橘园十一舍", "building", ""),
        ("橘园一舍便利店", "building", ""),
        ("西南大学", "amenity", "西南大学, 橘园一舍"),
        ("橘园一舍", "boundary", ""),
        ("橘园一舍", "", ""),
        ("橘园一舍", "building", "橘园一舍, 荣昌校区"),
    ],
)
def test_nominatim_rejects_single_unverified_building(name, category, display):
    session = Mock()
    session.get.return_value = _json_response(
        [{"lat": "29.821", "lon": "106.425", "name": name, "category": category, "display_name": display}]
    )
    with pytest.raises(DormitorySchemaError):
        resolve_dormitory_coordinates("西南大学北碚校区橘园1舍", session=session, amap_api_key="")


@pytest.mark.parametrize(
    ("label", "level", "district"),
    [
        ("重庆市北碚区西南大学橘园二舍", "兴趣点", "北碚区"),
        ("重庆市北碚区西南大学橘园一舍", "道路", "北碚区"),
        ("重庆市北碚区西南大学橘园一舍", "兴趣点", "荣昌区"),
        ("重庆市北碚区西南大学橘园一舍北门", "兴趣点", "北碚区"),
    ],
)
def test_amap_rejects_wrong_identity_or_granularity(label, level, district):
    session = Mock()
    session.get.return_value = _json_response(
        {
            "status": "1",
            "geocodes": [
                {"location": "106.425,29.821", "formatted_address": label, "level": level, "district": district},
            ],
        }
    )
    with pytest.raises(DormitorySchemaError):
        resolve_dormitory_coordinates("西南大学橘园1舍", session=session, amap_api_key="test")


def test_conflicting_exact_buildings_rejected_even_if_nearby():
    session = Mock()
    session.get.return_value = _json_response(
        [{"lat": lat, "lon": "106.425", "name": "竹园一舍", "category": "building"} for lat in ("29.821", "29.8211")]
    )
    with pytest.raises(DormitorySchemaError):
        resolve_dormitory_coordinates("西南大学竹园1舍", session=session, amap_api_key="")


def test_unsupported_school_address_does_not_query_maps():
    session = Mock()
    with pytest.raises(DormitorySchemaError):
        resolve_dormitory_coordinates("西南大学橘园1舍附近", session=session, amap_api_key="test")
    session.get.assert_not_called()


def test_amap_selects_rongchang_building_after_a_coarse_result():
    session = Mock()
    school = {
        "location": "105.59,29.40",
        "formatted_address": "重庆市荣昌区西南大学（荣昌校区）竹园一舍",
        "level": "兴趣点",
        "district": "荣昌区",
    }
    session.get.return_value = _json_response(
        {"status": "1", "geocodes": [dict(school, level="区县", location="105.60,29.41"), school]}
    )
    assert resolve_dormitory_coordinates(
        "西南大学(荣昌校区)竹园1舍", session=session, amap_api_key="test"
    ) == Coordinates(latitude=29.40, longitude=105.59)


def test_build_dormitory_queries_strips_subdistricts_and_repeated_campus_prefixes():
    queries, bounds, tokens = build_dormitory_queries(
        "重庆市北碚区天生街道西南大学西南大学(北碚校区)橘园12舍"
    )
    assert bounds is BEIBEI_CAMPUS
    assert tokens == ("橘园十二舍", "橘园12舍")
    assert queries[:2] == ["北碚 橘园十二舍", "北碚 橘园12舍"]

    rc_queries, rc_bounds, rc_tokens = build_dormitory_queries(
        "重庆市荣昌区昌州街道学院路160号西南大学(荣昌校区)竹园1舍"
    )
    assert rc_bounds is RONGCHANG_CAMPUS
    assert rc_tokens == ("竹园一舍", "竹园1舍")
    assert rc_queries[:2] == ["荣昌 竹园一舍", "荣昌 竹园1舍"]

    standalone_queries, standalone_bounds, standalone_tokens = build_dormitory_queries("荣昌校区竹园一舍")
    assert standalone_bounds is RONGCHANG_CAMPUS
    assert standalone_tokens == ("竹园一舍", "竹园1舍")
    assert standalone_queries == ["荣昌 竹园一舍", "荣昌 竹园1舍", "荣昌校区竹园一舍"]


def test_unknown_subdistrict_fails_closed_without_querying_maps():
    session = Mock()
    with pytest.raises(DormitorySchemaError):
        resolve_dormitory_coordinates(
            "重庆市北碚区未知街道西南大学橘园1舍", session=session, amap_api_key="test"
        )
    session.get.assert_not_called()


def test_amap_rejects_conflicting_exact_buildings():
    session = Mock()
    session.get.return_value = _json_response(
        {
            "status": "1",
            "geocodes": [
                {"location": location, "formatted_address": "西南大学橘园一舍", "level": "兴趣点", "district": "北碚区"}
                for location in ("106.425,29.821", "106.426,29.822")
            ],
        }
    )
    with pytest.raises(DormitorySchemaError):
        resolve_dormitory_coordinates("西南大学橘园1舍", session=session, amap_api_key="test")
