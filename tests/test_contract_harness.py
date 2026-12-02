"""Exercise the frozen contracts through the Python reference entry point."""

import json
import subprocess
import sys
from pathlib import Path

from swu_checkin.des import des

ROOT = Path(__file__).resolve().parents[1]
GOLDEN = ROOT / "tests" / "contract" / "golden"


def read_cases(name):
    return json.loads((GOLDEN / name).read_text(encoding="utf-8"))


def test_golden_export_is_reproducible(tmp_path):
    subprocess.run(
        [sys.executable, str(ROOT / "scripts/contract/export_golden.py"), "--output-dir", str(tmp_path)],
        check=True,
        cwd=ROOT,
        timeout=60,
    )
    names = {"api_models", "cli_cases", "des_vectors", "geocoding_vectors", "notify_cases", "oauth_fixtures"}
    assert {path.stem for path in tmp_path.glob("*.json")} == names
    for name in names:
        filename = f"{name}.json"
        assert json.loads((tmp_path / filename).read_text(encoding="utf-8")) == read_cases(filename)


def test_des_golden_vectors_match_python():
    cases = read_cases("des_vectors.json")
    samples = [row[key] for row in cases for key in ("username", "password")]
    assert set(range(18)) <= {len(value) for value in samples}
    assert any(any(ord(char) > 0xFFFF for char in value) for value in samples)
    assert any("中" in value or "文" in value for value in samples)
    assert any(not row["random"] for row in cases)
    for row in cases:
        assert des(row["username"], row["password"], row["random"]) == (row["expected_u"], row["expected_p"])


def test_cli_contract_cases_cover_critical_invariants():
    rows = read_cases("cli_cases.json")
    by_id = {row["id"]: row for row in rows}
    assert len(by_id) == len(rows)
    expected_exits = {
        "lock_busy": 0,
        "relative_lock": 1,
        "readonly_run": 2,
        "readonly_default": 0,
        "run_probe_conflict": 2,
        "status_missing": 0,
        "status_corrupt": 1,
        "submit_timeout_confirmed": 0,
    }
    for name, exit_code in expected_exits.items():
        assert by_id[name]["exit_code"] == exit_code
    assert by_id["lock_busy"]["stdout"] == by_id["readonly_run"]["stdout"] == ""
    assert by_id["lock_busy"]["stderr"] == "已有签到任务正在运行，本次跳过。\n"


def test_diff_cli_self_comparison_passes():
    command = f'"{sys.executable}" -m swu_checkin.cli'
    subprocess.run(
        [sys.executable, str(ROOT / "scripts/contract/diff_cli.py"), "--py-cmd", command, "--rs-cmd", command],
        check=True,
        cwd=ROOT,
        timeout=150,
    )
