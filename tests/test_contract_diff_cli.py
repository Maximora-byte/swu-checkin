"""Independent acceptance checks for the offline comparison runner."""

import importlib.util
import json
import subprocess
import sys
from pathlib import Path

import pytest

from swu_checkin.models import CheckinResult

ROOT = Path(__file__).resolve().parents[1]
RUNNER = ROOT / "scripts" / "contract" / "diff_cli.py"
SPEC = importlib.util.spec_from_file_location("diff_cli", RUNNER)
assert SPEC and SPEC.loader
diff_cli = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(diff_cli)


def compare(command):
    encoded = json.dumps(command)
    return subprocess.run(
        [sys.executable, str(RUNNER), "--py-cmd", encoded, "--rs-cmd", encoded],
        capture_output=True,
        encoding="utf-8",
        timeout=90,
    )


def test_identical_broken_clis_fail_without_printing_their_output(tmp_path):
    fake = tmp_path / "bad cli.py"
    fake.write_text("print('sensitive-child-diagnostic')\n", encoding="utf-8")
    result = compare([sys.executable, str(fake)])
    assert result.returncode == 1
    assert "lock_busy" in result.stderr
    assert "sensitive-child-diagnostic" not in result.stdout + result.stderr


@pytest.mark.parametrize(
    "alias_tmpdir",
    [
        False,
        pytest.param(True, marks=pytest.mark.skipif(sys.platform == "win32", reason="POSIX temporary directory alias")),
    ],
    ids=["direct", "symlink"],
)
def test_child_environment_uses_temporary_paths_and_strips_host_secrets(tmp_path, monkeypatch, alias_tmpdir):
    if alias_tmpdir:
        physical = tmp_path / "physical"
        physical.mkdir()
        alias = tmp_path / "alias"
        alias.symlink_to(physical, target_is_directory=True)
        monkeypatch.setenv("TMPDIR", str(alias))
    marker = tmp_path / "observed.json"
    fake = tmp_path / "capture.py"
    fake.write_text(
        "import json, os, pathlib\n"
        f"p = pathlib.Path({str(marker)!r})\n"
        "if not p.exists():\n"
        "    p.write_text(json.dumps([os.getcwd(), os.environ['HOME'], os.environ.get('SENTINEL_PRIVATE'), "
        "os.environ.get('SWUDK_PASSWORD'), os.environ['SWUDK_STATUS_FILE']]))\n",
        encoding="utf-8",
    )
    monkeypatch.setenv("SENTINEL_PRIVATE", "host-only")
    monkeypatch.setenv("SWUDK_PASSWORD", "host-password")
    assert compare([sys.executable, str(fake)]).returncode == 1
    cwd, home, secret, password, status = json.loads(marker.read_text())
    assert secret is None
    assert password != "host-password"
    assert Path(home).is_relative_to(cwd)
    assert Path(status).is_relative_to(cwd)
    assert not Path(cwd).exists()


def test_probe_duration_is_validated_before_normalization(tmp_path):
    case = {"id": "readonly_default", "exit_code": 0, "mode": "probe", "status": "no_task"}
    status = tmp_path / "status.json"
    payload = CheckinResult.from_status(0, attempts=1, duration_ms=1, mode="probe").to_dict()
    calls = [("GET", "/transition")]

    def validate(duration):
        payload["duration_ms"] = duration
        result = subprocess.CompletedProcess([], 0, json.dumps(payload), "")
        return diff_cli.validate(case, result, status, calls)

    assert validate(0) == validate(1234)
    for invalid in (-1, True, 0.25):
        with pytest.raises(ValueError):
            validate(invalid)
    calls.append(("POST", "/submit"))
    with pytest.raises(diff_cli.Mismatch, match="request sequence"):
        validate(1)


def test_submit_success_requires_valid_persistence_and_only_one_submit(tmp_path):
    case = {
        "id": "submit_timeout_confirmed",
        "exit_code": 0,
        "mode": "checkin",
        "status": "success",
        "max_submissions": 1,
        "max_confirmation_reads": 4,
    }
    status = tmp_path / "status.json"
    payload = CheckinResult.from_status(1, attempts=1, duration_ms=0, mode="checkin").to_json()
    result = subprocess.CompletedProcess([], 0, payload, "签到失败（stage=submit，请求超时）\n")
    calls = [("POST", "/submit")] + [("GET", "/transition")] * 4
    with pytest.raises(diff_cli.Mismatch, match="request sequence"):
        diff_cli.validate(case, result, status, [*calls, ("POST", "/submit")])
    status.write_text('{"unexpected":"field"}', encoding="utf-8")
    with pytest.raises(ValueError):
        diff_cli.validate(case, result, status, calls)
