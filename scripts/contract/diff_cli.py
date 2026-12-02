"""Compare two trusted CLI builds against offline golden cases.

Commands can be shell-style strings or JSON argv arrays. The latter preserve
arbitrary Windows paths and spaces. Child commands are never run in a shell.
For the two transport scenarios a native test build must answer
--contract-offline-version with "swu-contract-v1" and use SWU_CONTRACT_URL.
GET /transition returns a synthetic business transition response. POST /submit
deliberately withholds its response until confirmation starts (use a short
client read timeout). No production endpoints or credentials are needed.
"""

from __future__ import annotations

import argparse
import json
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
import threading
from contextlib import nullcontext
from datetime import datetime, timedelta
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from swu_checkin.models import CheckinResult
from swu_checkin.runtime_lock import RuntimeLock
from swu_checkin.storage import parse_run_status

ROOT = Path(__file__).resolve().parents[2]
CASES = ROOT / "tests" / "contract" / "golden" / "cli_cases.json"
TRANSPORT_CASES = {"readonly_default", "submit_timeout_confirmed"}
VERSION = "swu-contract-v1"


class Mismatch(ValueError):
    """Only fixed field names may be reported from a child process."""


def require(condition, field):
    if not condition:
        raise Mismatch(field)


def parse_command(value):
    if value.lstrip().startswith("["):
        parts = json.loads(value)
    else:
        parts = shlex.split(value, posix=os.name != "nt")
        if os.name == "nt":
            parts = [part.strip('"') for part in parts]
    if not isinstance(parts, list) or not parts or not all(isinstance(p, str) and p for p in parts):
        raise ValueError("command")
    executable = shutil.which(parts[0])
    if executable is None:
        raise ValueError("executable")
    return [str(Path(executable).absolute()), *parts[1:]]


class Stub(ThreadingHTTPServer):
    def __init__(self, case):
        self.case = case
        self.calls = []
        self.confirming = threading.Event()
        super().__init__(("127.0.0.1", 0), Handler)


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def parse_request(self):
        if not super().parse_request():
            return False
        self.server.calls.append((self.command, self.path))
        return True

    def do_POST(self):
        if self.path != "/submit":
            self.send_error(404)
            return
        self.server.confirming.wait(10)
        self.close_connection = True

    def do_GET(self):
        if self.path != "/transition":
            self.send_error(404)
            return
        self.server.confirming.set()
        records = []
        if self.server.case == "submit_timeout_confirmed":
            count = self.server.calls.count(("GET", "/transition"))
            records = [{"qdzt": "已签到" if count >= 4 else "未签到"}]
        payload = json.dumps({"data": {"records": records}}).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def install_python_adapter():
    """Loaded by sitecustomize in the isolated Python CLI subprocess only."""
    port = int(os.environ["SWU_CONTRACT_URL"].rsplit(":", 1)[1])

    def restrict_socket(event, args):
        if event == "socket.getaddrinfo" and args[:2] != ("127.0.0.1", port):
            raise PermissionError("offline contract")
        if event in {"socket.connect", "socket.sendto"} and args[1] != ("127.0.0.1", port):
            raise PermissionError("offline contract")

    sys.addaudithook(restrict_socket)
    if "--contract-offline-version" in sys.argv:
        print(VERSION, flush=True)
        os._exit(0)
    if os.environ["SWU_CONTRACT_CASE"] not in TRANSPORT_CASES:
        return

    import requests

    from swu_checkin.api_models import CheckinSubmission, DormitoryInfo, PendingTransition, StudentProfile, Transition
    from swu_checkin.service import CheckinService
    from swu_checkin.status import CheckinStatus

    base = os.environ["SWU_CONTRACT_URL"]

    class Client:
        def submit_checkin_form(self, **_):
            return requests.post(base + "/submit", timeout=(2, 0.25)).json()

        def get_transition(self):
            response = requests.get(base + "/transition", timeout=2)
            response.raise_for_status()
            return Transition.from_response(response.json())

    def prepare(_self, *_args, **_kwargs):
        client = Client()
        if os.environ["SWU_CONTRACT_CASE"] == "readonly_default":
            if client.get_transition() is not None:
                raise ValueError("unexpected fixture")
            return CheckinStatus.NO_TASK, client, None
        submission = CheckinSubmission(
            StudentProfile("fixture"),
            DormitoryInfo(0, 0, "fixture", "fixture"),
            PendingTransition("fixture", "fixture"),
        )
        return None, client, submission

    CheckinService._prepare_pre_submit = prepare


def child_env(work, case, port):
    # PYTHONPATH contains only the adapter, so each command imports its own build. Isolate all
    # credentials, platform state, temp files and configuration from the caller.
    (work / "sitecustomize.py").write_text(
        "import os\ntry:\n    from diff_cli import install_python_adapter\n    install_python_adapter()\n"
        "except BaseException:\n    os._exit(78)\n",
        encoding="utf-8",
    )
    env = {k: os.environ[k] for k in ("PATH", "SYSTEMROOT", "WINDIR", "PATHEXT", "LANG", "LC_ALL") if k in os.environ}
    for name in (
        "HOME",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "TMP",
        "TEMP",
        "TMPDIR",
        "XDG_CACHE_HOME",
        "XDG_CONFIG_HOME",
        "XDG_STATE_HOME",
        "XDG_DATA_HOME",
        "XDG_RUNTIME_DIR",
    ):
        env[name] = str(work)
    url = f"http://127.0.0.1:{port}"
    env.update(
        PYTHONPATH=os.pathsep.join(str(p) for p in (work, Path(__file__).resolve().parent)),
        PYTHONUTF8="1",
        # The package re-exports check_in, which imports cli. Running cli via
        # -m therefore emits this runpy-only warning before main() starts.
        PYTHONWARNINGS="ignore:'swu_checkin.cli' found in sys.modules:RuntimeWarning:runpy",
        PYTHONIOENCODING="utf-8",
        PYTHONNOUSERSITE="1",
        PYTHONDONTWRITEBYTECODE="1",
        UV_PROJECT=str(ROOT),
        UV_NO_SYNC="1",
        UV_OFFLINE="1",
        SWU_CONTRACT_CASE=case,
        SWU_CONTRACT_URL=url,
        HTTP_PROXY=url,
        HTTPS_PROXY=url,
        ALL_PROXY=url,
        NO_PROXY="127.0.0.1",
        SWUDK_LOCK_FILE=str(work / "checkin.lock"),
        SWUDK_STATUS_FILE=str(work / "status.json"),
    )
    if case == "relative_lock":
        env["SWUDK_LOCK_FILE"] = "relative.lock"
    return env


def run_child(command, args, env, work):
    return subprocess.run(
        [*command, *args],
        cwd=work,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        encoding="utf-8",
        timeout=20,
    )


def validate(case, result, status_file, calls):
    name = case["id"]
    require(result.returncode == case["exit_code"], "returncode")
    out, err = result.stdout, result.stderr
    if name in TRANSPORT_CASES:
        model = CheckinResult.from_dict(json.loads(out))
        probe = name == "readonly_default"
        require((model.mode, model.status, model.attempts) == (case["mode"], case["status"], 1), "result")
        require(err == ("" if probe else "签到失败（stage=submit，请求超时）\n"), "stderr")
        expected = [("GET", "/transition")] if probe else [("POST", "/submit")] + [("GET", "/transition")] * 4
        require(calls == expected, "request sequence")
        if not probe:
            require(calls.count(("POST", "/submit")) <= case["max_submissions"], "submission count")
            require(calls.count(("GET", "/transition")) <= case["max_confirmation_reads"], "confirmation count")
        out = model.to_dict()
        del out["duration_ms"]
    else:
        require(not calls, "unexpected requests")
        if "stdout_contains" in case:
            require(case["stdout_contains"] in out, "stdout")
        else:
            require(out == case["stdout"], "stdout")
        if "stderr_contains" in case:
            # Each parser prints its own executable name in the usage preamble.
            require(err.rstrip().endswith(case["stderr_contains"]), "stderr")
            err = case["stderr_contains"]
        else:
            require(err == case["stderr"], "stderr")
    if name == "submit_timeout_confirmed":
        stored = parse_run_status(json.loads(status_file.read_text(encoding="utf-8")))
        require(stored.successful and len(stored.attempts) == 1 and stored.attempts[0].code == 1, "status.json")
        stamp = datetime.fromisoformat(stored.attempts[0].at)
        require(stamp.utcoffset() == timedelta(hours=8) and stamp.date().isoformat() == stored.date, "status timestamp")
    elif name == "status_corrupt":
        require(status_file.read_bytes() == b"{", "status file changed")
    else:
        require(not status_file.exists(), "unexpected status file")
    return out, err


def execute(command, case):
    name = case["id"]
    with tempfile.TemporaryDirectory(prefix="swu-contract-") as directory, Stub(name) as server:
        work = Path(directory).resolve(strict=True)
        thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.02}, daemon=True)
        thread.start()
        try:
            env = child_env(work, name, server.server_port)
            for key, value in case.get("env", {}).items():
                require(key == "SWUDK_PROBE_ONLY" and value == "1", "fixture environment")
                env[key] = value
            status_file = work / "status.json"
            if name == "status_corrupt":
                status_file.write_bytes(b"{")
            if name in TRANSPORT_CASES:
                handshake = run_child(command, ["--contract-offline-version"], env, work)
                require(handshake.returncode == 0 and handshake.stdout.strip() == VERSION, "offline adapter")
                env.update(SWUDK_USERNAME="contract-fixture", SWUDK_PASSWORD="contract-placeholder")
            lock = work / "checkin.lock"
            with RuntimeLock(lock) if name == "lock_busy" else nullcontext():
                result = run_child(command, case["argv"], env, work)
            if name in {"readonly_default", "status_missing", "status_corrupt"}:
                require(not lock.exists(), "unexpected lock file")
            return validate(case, result, status_file, server.calls)
        finally:
            server.confirming.set()
            server.shutdown()
            thread.join()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--py-cmd", required=True)
    parser.add_argument("--rs-cmd", required=True)
    options = parser.parse_args()
    try:
        commands = [parse_command(options.py_cmd), parse_command(options.rs_cmd)]
        cases = json.loads(CASES.read_text(encoding="utf-8"))
        expected = {
            "lock_busy",
            "relative_lock",
            "readonly_run",
            "run_probe_conflict",
            "status_missing",
            "status_corrupt",
            *TRANSPORT_CASES,
        }
        require(len(cases) == len(expected) and {c["id"] for c in cases} == expected, "case inventory")
    except (ValueError, OSError, KeyError, TypeError):
        print("Invalid command or fixture inventory.", file=sys.stderr)
        return 1
    for case in cases:
        try:
            reference, candidate = [execute(command, case) for command in commands]
            require(reference == candidate, "implementations differ")
        except (ValueError, KeyError, TypeError, OSError, subprocess.TimeoutExpired) as error:
            field = str(error) if isinstance(error, Mismatch) else type(error).__name__
            print(f"{case['id']}: {field}", file=sys.stderr)
            return 1
    print(f"{len(cases)} offline CLI cases passed.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
