"""Regenerate the Rust migration's deterministic, synthetic, offline fixtures."""

import argparse
import hashlib
import json
import runpy
from dataclasses import asdict
from datetime import datetime
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import Mock

import requests

from swu_checkin import geocoding, notify, oauth_flow
from swu_checkin.api_models import ApiSchemaError, DormitoryInfo, LeaveRecords, StudentProfile, Transition
from swu_checkin.cli import LOCK_BUSY_MESSAGE, LOCK_ERROR_MESSAGE
from swu_checkin.coordinate_history import CoordinateHistoryStore
from swu_checkin.des import des
from swu_checkin.identity import choose_identity_code
from swu_checkin.models import CheckinResult
from swu_checkin.service import SUCCESS_CODES, business_response_succeeded
from swu_checkin.status import status_message

ROOT = Path(__file__).resolve().parents[2]
GOLDEN = ROOT / "tests" / "contract" / "golden"
DAY = "2001-02-03"
NOW = datetime.fromisoformat(DAY + "T12:00:00+08:00")
BUILDING = "测试园12舍"


def des_cases():
    samples = [("A" * n, "b" * n, "fixture") for n in range(18)]
    samples.extend(
        [("中文", "字😀段", "合成"), ("abc😀de", "😀😀😀", "key"), ("abcd😀", "空密钥", ""), ("abc😀", "", "")]
    )
    rows = []
    for username, password, key in samples:
        u, p = des(username, password, key)
        rows.append({"username": username, "password": password, "random": key, "expected_u": u, "expected_p": p})
    return rows


def cli_cases():
    probe_env = {"SWUDK_PROBE_ONLY": "1"}
    return [
        {"id": "lock_busy", "argv": ["run"], "exit_code": 0, "stdout": "", "stderr": LOCK_BUSY_MESSAGE + "\n"},
        {"id": "relative_lock", "argv": ["run"], "exit_code": 1, "stdout": "", "stderr": LOCK_ERROR_MESSAGE + "\n"},
        {
            "id": "readonly_run",
            "argv": ["run"],
            "env": probe_env,
            "exit_code": 2,
            "stdout": "",
            "stderr": "安全开关 SWUDK_PROBE_ONLY=1 已启用，拒绝执行正式签到。\n",
        },
        {
            "id": "readonly_default",
            "argv": ["--json"],
            "env": probe_env,
            "exit_code": 0,
            "mode": "probe",
            "status": "no_task",
        },
        {
            "id": "run_probe_conflict",
            "argv": ["--probe", "run"],
            "exit_code": 2,
            "stdout": "",
            "stderr_contains": "run 不能与旧式 --probe 同时使用",
        },
        {
            "id": "status_missing",
            "argv": ["status", "--file", "status.json"],
            "exit_code": 0,
            "stdout_contains": "尚无本地运行状态",
            "stderr": "",
        },
        {
            "id": "status_corrupt",
            "argv": ["status", "--file", "status.json"],
            "exit_code": 1,
            "stdout": "",
            "stderr": "无法读取本地状态文件\n",
        },
        {
            "id": "submit_timeout_confirmed",
            "argv": ["run", "--json"],
            "exit_code": 0,
            "mode": "checkin",
            "status": "success",
            "max_submissions": 1,
            "max_confirmation_reads": 4,
        },
    ]


def api_cases():
    student = {"data": {"subject": {"username": " synthetic-student "}}}
    columns = [{"prop": "qsqddd", "value": BUILDING}, {"prop": "qdbj", "value": "TEST"}]
    point = {"prop": "qddz", "latitude": 1.25, "longitude": 2.5}
    dorm = []
    for name, points in [("school", [point]), ("fallback", []), ("ambiguous", [point, point])]:
        payload = {"data": {"columnList": columns + points}}
        address = DormitoryInfo.extract_address_for_map_fallback(payload)
        try:
            expected = asdict(DormitoryInfo.from_response(payload))
        except ApiSchemaError:
            expected = None
        dorm.append(
            {"id": name, "input": payload, "expected": expected, "fallback": asdict(address) if address else None}
        )
    transitions = []
    for key, records in [
        ("empty", []),
        ("pending", [{"id": 1, "formId": "sample", "qdzt": "未签到"}]),
        ("checked", [{"qdzt": "已签到"}]),
        ("missing_id", [{"qdzt": "未签到", "formId": "sample"}]),
    ]:
        payload = {"data": {"records": records}}
        transition = Transition.from_response(payload)
        row = {"id": key, "input": payload, "expected": asdict(transition) if transition else None}
        if transition and not transition.is_checked_in:
            try:
                row["pending"] = asdict(transition.require_pending())
            except ApiSchemaError:
                row["pending_error"] = "ApiSchemaError"
        transitions.append(row)
    active = {"lcztmc": "已同意", "kssj": DAY + " 00:00", "jssj": DAY + " 23:59"}
    denied = {"lcztmc": "未同意"}
    leaves = []
    for name, pages in [
        ("pagination", [[denied], [active]]),
        ("denied", [[denied], []]),
        ("active", [[active]]),
        ("malformed", [[{"lcztmc": "已同意"}], []]),
    ]:
        payloads = [{"data": {"records": page}} for page in pages]
        parsed = [LeaveRecords.from_response(p) for p in payloads]
        combined = LeaveRecords(tuple(r for p in parsed for r in p.records), any(p.malformed for p in parsed))
        leaves.append(
            {"id": name, "pages": payloads, "now": NOW.isoformat(), "expected": combined.evaluate(now=NOW).value}
        )
    signals = [{"code": code} for code in sorted(SUCCESS_CODES)]
    signals += [{"code": "0", "success": False}, {"code": "unknown"}, {}, [], {"data": {"ok": True}}]
    return {
        "student": [{"input": student, "expected": asdict(StudentProfile.from_response(student))}],
        "dormitory": dorm,
        "transitions": transitions,
        "leave": leaves,
        "submission": [{"input": item, "expected": business_response_succeeded(item)} for item in signals],
    }


def geo_cases(tmp):
    queries = []
    fences = []
    for bounds, building in [(geocoding.BEIBEI_CAMPUS, BUILDING), (geocoding.RONGCHANG_CAMPUS, "荣昌校区测试园十二舍")]:
        strings, campus, tokens = geocoding.build_dormitory_queries(building)
        queries.append({"building": building, "campus": campus.name, "queries": strings, "tokens": tokens})
        for lat, lon in [
            (bounds.min_lat, bounds.min_lon),
            (bounds.max_lat, bounds.max_lon),
            (bounds.max_lat + 0.01, bounds.min_lon),
            (bounds.min_lat, bounds.min_lon - 0.01),
        ]:
            fences.append(
                {"campus": bounds.name, "latitude": lat, "longitude": lon, "expected": bounds.contains(lat, lon)}
            )
    # Artificial grid points derived from the published bounding rectangle, never a user's position.
    bounds = geocoding.BEIBEI_CAMPUS
    lat = round(bounds.min_lat + 0.02, 2)
    lon = round(bounds.min_lon + 0.02, 2)
    providers = []
    for provider in ("amap", "nominatim"):
        for count in (1, 2):
            candidates = []
            for i in range(count):
                if provider == "amap":
                    candidates.append(
                        {
                            "formatted_address": BUILDING,
                            "level": "兴趣点",
                            "district": "北碚区",
                            "location": f"{lon + i * 0.01:.2f},{lat}",
                        }
                    )
                else:
                    candidates.append(
                        {"name": BUILDING, "category": "building", "lat": str(lat), "lon": f"{lon + i * 0.01:.2f}"}
                    )
            payload = {"status": "1", "geocodes": candidates} if provider == "amap" else candidates
            session = Mock()
            session.get.return_value.status_code = 200
            session.get.return_value.json.return_value = payload
            try:
                coords = geocoding.resolve_dormitory_coordinates(
                    BUILDING, session=session, amap_api_key="fixture" if provider == "amap" else ""
                )
                expected = asdict(coords)
            except ApiSchemaError:
                expected = None
            providers.append({"provider": provider, "building": BUILDING, "input": payload, "expected": expected})
    history = []
    path = tmp / "coordinate-history.json"
    for version, source in [(1, "school"), (1, "map"), (2, "school"), (2, "map")]:
        entry = {
            "building_key": hashlib.sha256(BUILDING.encode()).hexdigest(),
            "latitude": lat,
            "longitude": lon,
            "recorded_at": NOW.isoformat(),
            "source": source,
        }
        payload = {"version": version, "entries": [entry]}
        path.write_text(json.dumps(payload), encoding="utf-8")
        path.chmod(0o600)
        found = CoordinateHistoryStore(path).load_latest(BUILDING)
        history.append({"building": BUILDING, "input": payload, "expected": asdict(found) if found else None})
    return {
        "queries": queries,
        "fences": fences,
        "providers": providers,
        "history": history,
        "wgs84_to_gcj02": [
            {
                "latitude": lat,
                "longitude": lon,
                "tolerance": 1e-9,
                "expected": asdict(geocoding.wgs84_to_gcj02(lat, lon)),
            }
        ],
    }


def oauth_cases():
    # Share the existing synthetic regression transcript. Its session serves only in-memory responses.
    reference = runpy.run_path(str(ROOT / "tests" / "test_oauth_flow.py"))
    session, *_ = reference["_valid_discovery_session"]()
    responses = list(session._responses)
    replay = reference["FakeSession"](responses)
    flow = oauth_flow.discover_login_flow(replay)
    transcript = [
        {
            "request": url,
            "response_url": res.url,
            "status": res.status_code,
            "location": res.headers.get("Location"),
            "html": res.content.decode("utf-8"),
        }
        for (url, _), res in zip(replay.get_calls, responses, strict=True)
    ]
    callback = "https://uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize"
    landing = "https://of.swu.edu.cn/&ticket=ST-fixture"
    checks = []
    for status, url, validate in [
        (412, callback + "?ticket=ST-fixture", oauth_flow.validate_idm_login_response),
        (412, callback + "?ticket=x&ticket=y", oauth_flow.validate_idm_login_response),
        (404, landing, oauth_flow.validate_cas_callback_response),
        (404, "https://untrusted.invalid/&ticket=ST-fixture", oauth_flow.validate_cas_callback_response),
    ]:
        response = reference["_response"](status, url)
        try:
            validate(response)
            accepted = True
        except requests.HTTPError:
            accepted = False
        checks.append({"status": status, "url": url, "accepted": accepted})
    tickets = [
        callback + "?ticket=x&ticket=y",
        callback + ":wrong",
        "https://untrusted.invalid/?ticket=x",
        callback.replace(".cn/", ".cn:8443/") + "?ticket=x",
        oauth_flow.CAS_SERVICE_URL + "#/casLogin?from=/appCenter&ticket=ST-fixture",
    ]
    html = '<input name="identityDefault"><script>var defaultCodes = "u:本科生;p:研究生";</script>'
    return {
        "discovery": {
            "responses": transcript,
            "expected_login_page": flow.login_page_url,
            "expected_form_action": flow.form_action,
        },
        "callbacks": checks,
        "tickets": [{"url": url, "expected": oauth_flow.extract_ticket_from_url(url)} for url in tickets],
        "identity": {"html": html, "expected": choose_identity_code(html)},
    }


def notify_cases(tmp):
    attempt = {"at": NOW.isoformat(), "code": 1, "message": status_message(1)}
    valid = {"date": DAY, "successful": True, "attempts": [attempt]}
    path = tmp / "status.json"
    states = []
    for name, payload in [
        ("today", valid),
        ("expired", {**valid, "date": "2001-02-02"}),
        ("malformed", {"attempts": [None]}),
        ("empty", {**valid, "successful": False, "attempts": []}),
    ]:
        path.write_text(json.dumps(payload), encoding="utf-8")
        attempts, error = notify._load_status(path, DAY)
        states.append({"id": name, "input": payload, "expected_message": notify._build_message(attempts, DAY, error)})
    result = CheckinResult.from_status(1, attempts=1, duration_ms=0, mode="checkin").to_dict()
    schema = []
    for patch in [
        {},
        {"schema_version": True},
        {"duration_ms": -1},
        {"attempts": 0},
        {"mode": "probe"},
        {"extra": "fixture"},
        {"message": "unexpected"},
    ]:
        item = {**result, **patch}
        try:
            CheckinResult.from_dict(item)
            accepted = True
        except ValueError:
            accepted = False
        schema.append({"input": item, "accepted": accepted})
    markers = []
    for suffix in ["", "-email"]:
        for prefix in ["notified", "notify-attempt"]:
            shared = tmp / f"producer-{prefix}{suffix}"
            shared.mkdir()
            legacy = f"{prefix}-{DAY}{suffix}"
            (shared / legacy).touch()
            private = tmp / f"private-{prefix}{suffix}"
            notify._prepare_state(private, shared, DAY)
            private_files = {p.name: p.read_text(encoding="utf-8") for p in sorted(private.iterdir())}
            markers.append({"legacy": legacy, "expected_private": private_files})
    return {"today": DAY, "statuses": states, "schema_v1": schema, "markers": markers}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", type=Path, default=GOLDEN)
    args = parser.parse_args()
    with TemporaryDirectory() as directory:
        tmp = Path(directory)
        documents = {
            "des_vectors": des_cases(),
            "cli_cases": cli_cases(),
            "api_models": api_cases(),
            "geocoding_vectors": geo_cases(tmp),
            "oauth_fixtures": oauth_cases(),
            "notify_cases": notify_cases(tmp),
        }
    args.output_dir.mkdir(parents=True, exist_ok=True)
    for name, data in documents.items():
        (args.output_dir / f"{name}.json").write_text(
            json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8", newline="\n"
        )


if __name__ == "__main__":
    main()
