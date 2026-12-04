"""Real Android Rust UniFFI bridge/core with synthetic transport and no school traffic."""

import importlib.util
import json
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
USER = "synthetic-user"
SECRET = "synthetic-password"


def load_swu_android_ffi(tmp_path_factory):
    """Build host `swu-android-ffi` with `synthetic-test` and load its UniFFI Python bindings."""
    existing = sys.modules.get("swu_android_ffi")
    if existing is not None and hasattr(existing, "run_environment_probe"):
        return existing

    if sys.platform == "win32":
        lib_name = "swu_android_ffi.dll"
    elif sys.platform == "darwin":
        lib_name = "libswu_android_ffi.dylib"
    else:
        lib_name = "libswu_android_ffi.so"

    subprocess.run(
        ["cargo", "build", "--locked", "-p", "swu-android-ffi", "--features", "synthetic-test"],
        cwd=ROOT,
        check=True,
    )
    meta = json.loads(
        subprocess.check_output(
            ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
            cwd=ROOT,
            text=True,
            encoding="utf-8",
        )
    )
    lib_path = Path(meta["target_directory"]) / "debug" / lib_name
    if not lib_path.is_file():
        raise FileNotFoundError(f"missing built host FFI library: {lib_path}")

    out_dir = tmp_path_factory.mktemp("uniffi_py")
    subprocess.run(
        [
            "cargo",
            "run",
            "--locked",
            "--manifest-path",
            str(ROOT / "android/bindgen/Cargo.toml"),
            "--",
            "generate",
            "--library",
            str(lib_path),
            "--language",
            "python",
            "--out-dir",
            str(out_dir),
        ],
        cwd=ROOT,
        check=True,
    )
    shutil.copy2(lib_path, out_dir / lib_name)

    spec = importlib.util.spec_from_file_location("swu_android_ffi", out_dir / "swu_android_ffi.py")
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules["swu_android_ffi"] = module
    spec.loader.exec_module(module)
    return module


class Broker:
    def __init__(self, handler=None):
        self.cancelled = False
        self.prompts = 0
        self.handler = handler or (lambda _image: "Ab12")

    def is_cancelled(self) -> bool:
        return self.cancelled

    def request(self, image_bytes: bytes) -> str | None:
        self.prompts += 1
        assert image_bytes.startswith(b"\x89PNG\r\n\x1a\n")
        return self.handler(image_bytes)


@pytest.fixture(scope="module")
def ffi(tmp_path_factory):
    return load_swu_android_ffi(tmp_path_factory)


@pytest.fixture
def adapter(ffi, tmp_path):
    broker = Broker()
    lock_path = str(tmp_path / "manual.lock")
    client = ffi.AndroidCheckinClient.new_synthetic(broker, lock_path)
    return client, broker, lock_path, ffi


def run(client, mode, confirmed=False, **kwargs):
    return json.loads(client.run(mode, kwargs.get("username", USER), kwargs.get("password", SECRET), confirmed))


def test_query_and_diagnose_never_submit_and_no_token_file(adapter, tmp_path):
    client, _broker, _lock_path, _ffi = adapter
    assert run(client, "probe")["status"] == "probe_pending"
    checks = run(client, "diagnose")["checks"]
    assert set(checks) == {"authentication", "leave_policy", "student_profile", "dormitory_schema", "checkin_api"}
    assert all(checks.values())
    assert client.synthetic_submissions() == 0
    assert {path.name for path in tmp_path.iterdir()} == {"manual.lock"}
    assert client.synthetic_has_cached_token(USER)


def test_submit_needs_confirmation_and_confirms_server_state(adapter):
    client, _broker, _lock_path, _ffi = adapter
    assert run(client, "checkin")["error"] == "confirmation_required"
    assert client.synthetic_submissions() == 0
    assert run(client, "probe")["status"] == "probe_pending"
    assert run(client, "checkin", True)["status"] == "success"
    assert client.synthetic_submissions() == 1
    assert run(client, "checkin", True)["status"] == "already_checked_in"
    assert client.synthetic_submissions() == 1


def test_cancel_after_read_before_submit_cannot_send(adapter):
    client, broker, _lock_path, _ffi = adapter

    def cancel_after_captcha(_image):
        broker.cancelled = True
        return "Ab12"

    broker.handler = cancel_after_captcha
    assert run(client, "checkin", True)["error"] == "cancelled"
    assert broker.prompts == 1
    assert client.synthetic_submissions() == 0

    assert run(client, "checkin", True)["error"] == "cancelled"
    assert broker.prompts == 1
    assert client.synthetic_submissions() == 0


def test_captcha_cancel_stops_before_authentication(adapter):
    client, broker, _lock_path, _ffi = adapter
    broker.handler = lambda _image: None
    assert run(client, "probe")["status"] == "login_failed"
    assert client.synthetic_submissions() == 0
    assert not client.synthetic_has_cached_token(USER)


def test_cached_token_cannot_cross_account_or_credential_change(adapter):
    client, _broker, _lock_path, _ffi = adapter
    assert run(client, "probe")["status"] == "probe_pending"
    assert client.synthetic_has_cached_token(USER)
    assert run(client, "probe", password="different-password")["error"] == "operation_failed"
    assert not client.synthetic_has_cached_token(USER)
    client.synthetic_set_student("different-student")
    assert run(client, "checkin", True)["status"] == "data_error"
    assert client.synthetic_submissions() == 0


def test_cross_process_ownership_blocks_operation(adapter):
    client, _broker, lock_path, ffi = adapter
    ffi_dir = str(Path(ffi.__file__).resolve().parent)
    helper = (
        "import sys\n"
        "sys.path.insert(0, sys.argv[1])\n"
        "import swu_android_ffi as ffi\n"
        "assert ffi.debug_lock_hold(sys.argv[2])\n"
        "print('LOCKED', flush=True)\n"
        "sys.stdin.readline()\n"
        "ffi.debug_lock_release()\n"
    )
    proc = subprocess.Popen(
        [sys.executable, "-c", helper, ffi_dir, lock_path],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    stderr_output = ""
    try:
        assert proc.stdout is not None and proc.stdin is not None
        ready = proc.stdout.readline().strip()
        if ready != "LOCKED":
            stderr_output = proc.stderr.read() if proc.stderr is not None else ""
        assert ready == "LOCKED", stderr_output
        assert run(client, "checkin", True)["error"] == "busy"
    finally:
        if proc.stdin is not None:
            try:
                proc.stdin.write("\n")
                proc.stdin.flush()
            except OSError:
                pass
            proc.stdin.close()
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)
        if proc.stdout is not None:
            proc.stdout.close()
        if proc.stderr is not None:
            if not stderr_output:
                stderr_output = proc.stderr.read()
            proc.stderr.close()
    assert proc.returncode == 0, stderr_output
    assert client.synthetic_submissions() == 0

    assert ffi.debug_lock_hold(lock_path)
    try:
        assert not ffi.debug_lock_try_once(lock_path)
        assert run(client, "checkin", True)["error"] == "busy"
        assert client.synthetic_submissions() == 0
    finally:
        ffi.debug_lock_release()
    assert ffi.debug_lock_try_once(lock_path)


def test_failure_never_returns_exception_secrets(adapter):
    client, broker, _lock_path, ffi = adapter
    client.synthetic_set_unexpected_failure(True)
    result = run(client, "probe")
    assert result == {"schema_version": 1, "error": "operation_failed"}
    assert client.synthetic_submissions() == 0

    with pytest.raises(ffi.BridgeError):
        ffi.AndroidCheckinClient.new_synthetic(broker, "relative-only.lock")


def test_absent_task_is_not_submitted(adapter):
    client, _broker, _lock_path, _ffi = adapter
    client.synthetic_set_state("no_task")
    assert run(client, "checkin", True)["status"] == "no_task"
    assert client.synthetic_submissions() == 0
