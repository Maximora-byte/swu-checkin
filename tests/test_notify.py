import ctypes
import json
import os
import signal
import subprocess
import sys
import time
from pathlib import Path
from unittest.mock import Mock

import pytest

from swu_checkin import notify

SECRET = "synthetic-token-target-message"


@pytest.fixture
def fake_cli(monkeypatch, tmp_path):
    """Only run a synthetic CLI, with no inherited user configuration."""
    monkeypatch.setenv("HOME", str(tmp_path))
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path))
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path))
    monkeypatch.setenv("OPENCLAW_STATE_DIR", str(tmp_path))
    monkeypatch.setenv("SWUDK_STATE_DIR", str(tmp_path / "shared"))
    monkeypatch.setenv("SWUDK_NOTIFY_STATE_DIR", str(tmp_path / "private"))
    monkeypatch.setenv("SWUDK_TELEGRAM_BOT_TOKEN", "12345:synthetic")
    monkeypatch.setenv("SWUDK_NOTIFY_TARGET", SECRET)
    monkeypatch.setattr(notify, "today_shanghai", lambda: "2026-09-17")
    script = tmp_path / "fake_cli.py"
    popen = subprocess.Popen
    calls = []

    def launch(command, **kwargs):
        calls.append(command)
        return popen([sys.executable, str(script)], **kwargs)

    monkeypatch.setattr(notify.subprocess, "Popen", launch)

    def configure(source):
        script.write_text(source, encoding="utf-8")
        return calls

    return configure


def test_nonzero_has_bounded_safe_diagnostic(fake_cli, tmp_path, capsys):
    calls = fake_cli(f"import sys\nprint({SECRET!r} * 10000)\nprint({SECRET!r}, file=sys.stderr)\nsys.exit(7)\n")
    assert notify.main() == 1
    diagnostic = capsys.readouterr().err
    assert "stage=send" in diagnostic
    assert "reason=nonzero_exit" in diagnostic
    assert "outcome=unknown_after_send" in diagnostic
    assert "exit=7" in diagnostic
    assert "elapsed_ms=" in diagnostic
    assert SECRET not in diagnostic
    assert len(diagnostic) < 256
    assert len(calls) == 1
    assert not (tmp_path / "private" / "notified-2026-09-17").exists()


@pytest.mark.skipif(os.name != "posix", reason="POSIX signal exit status")
def test_signal_exit_is_classified_without_output(fake_cli, tmp_path, capsys):
    calls = fake_cli(f"import os, signal\nprint({SECRET!r}, flush=True)\nos.kill(os.getpid(), signal.SIGTERM)\n")
    assert notify.main() == 1
    diagnostic = capsys.readouterr().err
    assert "reason=signal_exit outcome=unknown_after_send" in diagnostic
    assert "signal=15" in diagnostic
    assert SECRET not in diagnostic
    assert len(calls) == 1
    assert not (tmp_path / "private" / "notified-2026-09-17").exists()


def test_spawn_failure_is_safe_and_not_retried(fake_cli, monkeypatch, tmp_path, capsys):
    fake_cli("raise AssertionError('must not run')")
    launch = Mock(side_effect=OSError(SECRET))
    monkeypatch.setattr(notify.subprocess, "Popen", launch)
    assert notify.main() == 1
    diagnostic = capsys.readouterr().err
    assert "stage=spawn reason=spawn_error outcome=not_sent" in diagnostic
    assert "elapsed_ms=" in diagnostic
    assert SECRET not in diagnostic
    assert len(diagnostic) < 256
    launch.assert_called_once()
    assert not (tmp_path / "private" / "notified-2026-09-17").exists()


@pytest.mark.skipif(sys.platform != "linux", reason="Linux /proc and subreaper integration")
@pytest.mark.parametrize("root_exits_on_term", [False, True])
def test_timeout_stops_descendants_with_inherited_output(fake_cli, monkeypatch, tmp_path, capsys, root_exits_on_term):
    # Adopt only our orphaned fake descendants so the test can reap them too.
    libc = ctypes.CDLL(None, use_errno=True)
    previous = ctypes.c_int()
    assert libc.prctl(37, ctypes.byref(previous), 0, 0, 0) == 0
    assert libc.prctl(36, 1, 0, 0, 0) == 0
    source = f"""import os, signal, subprocess, sys, time
from pathlib import Path
root = Path({str(tmp_path)!r})
role = int(sys.argv[1]) if len(sys.argv) > 1 else 0
signal.signal(signal.SIGTERM, signal.SIG_IGN)
if role == 0 and {root_exits_on_term!r}:
    signal.signal(signal.SIGTERM, signal.SIG_DFL)
(root / ("pid-" + str(role))).write_text(str(os.getpid()))
if role < 2:
    subprocess.Popen([sys.executable, __file__, str(role + 1)])
# Simulate a potentially delivered send; stdout/stderr are inherited by descendants.
if role == 2:
    (root / "send-attempted").write_text("unknown")
while True:
    time.sleep(0.05)
"""
    calls = fake_cli(source)
    monkeypatch.setattr(notify, "SEND_TIMEOUT", 0.6, raising=False)
    monkeypatch.setattr(notify, "TERMINATE_GRACE", 0.1, raising=False)
    # Keep the pre-fix reproduction bounded without changing its cleanup behavior.
    run = subprocess.run

    def short_run(*args, **kwargs):
        kwargs["timeout"] = 0.6
        return run(*args, **kwargs)

    monkeypatch.setattr(notify.subprocess, "run", short_run)
    pids = []
    try:
        started = time.monotonic()
        assert notify.main() == 1
        assert time.monotonic() - started < 3
        pids = [int((tmp_path / f"pid-{role}").read_text()) for role in range(3)]
        assert (tmp_path / "send-attempted").exists()
        assert len(calls) == 1
        assert not (tmp_path / "private" / "notified-2026-09-17").exists()
        # KILL delivery is asynchronous for non-child descendants: allow scheduling.
        # A zombie is terminated, not a live worker; finally reaps adopted children.
        for pid in pids:
            stat = Path(f"/proc/{pid}/stat")
            deadline = time.monotonic() + 0.5
            while stat.exists() and stat.read_text().split()[2] != "Z" and time.monotonic() < deadline:
                time.sleep(0.01)
            assert not stat.exists() or stat.read_text().split()[2] == "Z", f"live fake descendant: {pid}"
        diagnostic = capsys.readouterr().err
        assert "reason=timeout outcome=unknown_after_send" in diagnostic
        assert "elapsed_ms=" in diagnostic
        assert SECRET not in diagnostic
    finally:
        for pidfile in tmp_path.glob("pid-*"):
            pid = int(pidfile.read_text())
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            try:
                os.waitpid(pid, 0)
            except ChildProcessError:
                pass
        assert libc.prctl(36, previous.value, 0, 0, 0) == 0


def test_cleanup_wait_is_bounded(fake_cli, monkeypatch, tmp_path, capsys):
    fake_cli("raise AssertionError('must not run')")
    process = Mock(pid=12345)
    process.wait.side_effect = subprocess.TimeoutExpired(SECRET, 60)
    monkeypatch.setattr(notify.subprocess, "Popen", Mock(return_value=process))
    if os.name == "posix":
        monkeypatch.setattr(notify.os, "killpg", Mock())
    monkeypatch.setattr(notify.time, "sleep", Mock())
    assert notify.main() == 1
    assert all(call.kwargs.get("timeout") for call in process.wait.call_args_list)
    diagnostic = capsys.readouterr().err
    assert "reason=cleanup_timeout outcome=unknown_after_send" in diagnostic
    assert SECRET not in diagnostic
    assert not (tmp_path / "private" / "notified-2026-09-17").exists()


def test_exit_zero_preserves_cli_marker_contract(fake_cli, monkeypatch, tmp_path, capsys):
    dry_run = False
    calls = fake_cli(f"print({SECRET!r})\n")
    monkeypatch.setenv("SWUDK_NOTIFY_DRY_RUN", "1" if dry_run else "0")
    assert notify.main() == 0
    marker = tmp_path / "private" / "notified-2026-09-17"
    assert marker.read_text() == "sent\n"
    if os.name == "posix":
        assert marker.stat().st_mode & 0o777 == 0o600
    assert ("--dry-run" in calls[0]) is dry_run
    assert calls[0] == [sys.executable, "-m", "swu_checkin.telegram_notify"]
    assert SECRET not in str(calls[0])
    assert notify.main() == 0  # An existing marker skips a second launch.
    assert len(calls) == 1
    captured = capsys.readouterr()
    assert SECRET not in captured.out + captured.err


def _write_status(state_dir, *, code: int = 1, message: str = "签到成功") -> None:
    payload = {
        "date": "2026-09-17",
        "successful": code in (1, 2, 5),
        "attempts": [{"at": "2026-09-17T21:00:00", "code": code, "message": message}],
    }
    (state_dir / "shared").mkdir(exist_ok=True)
    (state_dir / "shared" / "status.json").write_text(json.dumps(payload), encoding="utf-8")


def test_notifier_requires_external_target(monkeypatch: pytest.MonkeyPatch, tmp_path, capsys):
    _write_status(tmp_path)
    monkeypatch.setenv("SWUDK_STATE_DIR", str(tmp_path / "shared"))
    monkeypatch.setenv("SWUDK_NOTIFY_STATE_DIR", str(tmp_path / "private"))
    monkeypatch.setenv("SWUDK_TELEGRAM_BOT_TOKEN", "12345:synthetic")
    monkeypatch.delenv("SWUDK_NOTIFY_TARGET", raising=False)
    monkeypatch.setattr(notify, "today_shanghai", lambda: "2026-09-17")
    run = Mock()
    monkeypatch.setattr(notify.subprocess, "Popen", run)

    assert notify.main() == 2
    run.assert_not_called()
    assert "缺少 SWUDK_NOTIFY_TARGET" in capsys.readouterr().err


def test_notifier_timeout_does_not_mark_day_as_sent(fake_cli, monkeypatch, tmp_path, capsys):
    _write_status(tmp_path)
    fake_cli("import time\ntime.sleep(30)\n")
    monkeypatch.setattr(notify, "SEND_TIMEOUT", 0.1)
    monkeypatch.setattr(notify, "TERMINATE_GRACE", 0.05)

    assert notify.main() == 1
    assert "reason=timeout outcome=unknown_after_send" in capsys.readouterr().err
    assert not (tmp_path / "private" / "notified-2026-09-17").exists()


@pytest.mark.skipif(os.name != "posix", reason="POSIX process groups")
@pytest.mark.parametrize("probe_error", [None, ProcessLookupError(), PermissionError(), OSError()])
def test_kill_permission_error_requires_group_absence_after_reaping(monkeypatch, probe_error):
    """Darwin may reject KILL of a zombie-only group; an exited leader alone is insufficient."""
    process = Mock(pid=12345)
    denied = PermissionError("synthetic cleanup denial")
    events = []

    def killpg(pid, sig):
        assert pid == process.pid
        events.append(sig)
        if sig == signal.SIGKILL:
            raise denied
        if sig == 0 and probe_error is not None:
            raise probe_error

    def wait(*, timeout):
        assert timeout == notify.TERMINATE_GRACE
        events.append("reap")
        return -signal.SIGTERM

    process.wait.side_effect = wait
    monkeypatch.setattr(notify.os, "killpg", killpg)
    monkeypatch.setattr(notify.time, "sleep", Mock())
    if isinstance(probe_error, ProcessLookupError):
        notify._stop_send(process)
    else:
        with pytest.raises(PermissionError) as exc:
            notify._stop_send(process)
        assert exc.value is denied
    # No destructive signals after reaping releases the leader's PID reservation.
    assert events == [signal.SIGTERM, signal.SIGKILL, "reap", 0]
    process.wait.assert_called_once_with(timeout=notify.TERMINATE_GRACE)


@pytest.mark.skipif(os.name != "posix", reason="POSIX process groups")
def test_kill_permission_error_does_not_skip_bounded_reap(monkeypatch):
    process = Mock(pid=12345)
    process.wait.side_effect = subprocess.TimeoutExpired("synthetic", notify.TERMINATE_GRACE)
    killpg = Mock(side_effect=[None, PermissionError()])
    monkeypatch.setattr(notify.os, "killpg", killpg)
    monkeypatch.setattr(notify.time, "sleep", Mock())
    with pytest.raises(subprocess.TimeoutExpired):
        notify._stop_send(process)
    process.wait.assert_called_once_with(timeout=notify.TERMINATE_GRACE)
    assert [call.args[1] for call in killpg.call_args_list] == [signal.SIGTERM, signal.SIGKILL]


@pytest.mark.skipif(os.name != "posix", reason="POSIX process groups")
def test_term_permission_error_is_not_suppressed(monkeypatch):
    process = Mock(pid=12345)
    killpg = Mock(side_effect=PermissionError())
    monkeypatch.setattr(notify.os, "killpg", killpg)
    with pytest.raises(PermissionError):
        notify._stop_send(process)
    killpg.assert_called_once_with(process.pid, signal.SIGTERM)
    process.wait.assert_not_called()


@pytest.mark.skipif(os.name != "posix", reason="POSIX process groups")
@pytest.mark.parametrize("probe_error", [None, PermissionError(), OSError()])
def test_denied_group_cleanup_preserves_quarantine(fake_cli, monkeypatch, tmp_path, capsys, probe_error):
    fake_cli("raise AssertionError('must not run')")
    process = Mock(pid=12345)
    process.wait.side_effect = [subprocess.TimeoutExpired("synthetic", 60), -signal.SIGTERM]
    launch = Mock(return_value=process)
    denied = PermissionError("synthetic cleanup denial")
    monkeypatch.setattr(notify.subprocess, "Popen", launch)
    monkeypatch.setattr(notify.os, "killpg", Mock(side_effect=[None, denied, probe_error]))
    monkeypatch.setattr(notify.time, "sleep", Mock())
    assert notify.main() == 1
    assert "reason=cleanup_error outcome=unknown_after_send" in capsys.readouterr().err
    assert not (tmp_path / "private" / "notified-2026-09-17").exists()
    assert (tmp_path / "private" / "notify-attempt-2026-09-17").read_text() == "delivery_unverified\n"
    assert notify.main() == 1
    launch.assert_called_once()


@pytest.mark.skipif(os.name != "posix", reason="POSIX process groups")
@pytest.mark.parametrize("failure", ["term", "alive", "probe_permission", "probe_oserror", "reap", "timeout"])
def test_cleanup_failure_cli_does_not_leak_chained_command(tmp_path, failure):
    """Exercise the module entrypoint with Python's real uncaught-exception reporting."""
    target = "synthetic-private-target"
    message = "synthetic-private-message"
    _write_status(tmp_path, message=message)
    source = """
import os
import runpy
import signal
import subprocess
import sys
from pathlib import Path
from unittest.mock import Mock, patch
from swu_checkin import time_utils

failure = sys.argv[1]
state = Path(os.environ["SWUDK_NOTIFY_STATE_DIR"]).parent
time_utils.today_shanghai = lambda: "2026-09-17"

def launch(command, **kwargs):
    with (state / "launches").open("a") as stream:
        stream.write("launch\\n")
    timeout = subprocess.TimeoutExpired(command, 60)
    reap = OSError("synthetic-private-cleanup") if failure == "reap" else -signal.SIGTERM
    if failure == "timeout":
        reap = timeout
    return Mock(pid=12345, wait=Mock(side_effect=[timeout, reap]))

def killpg(pid, sig):
    assert pid == 12345
    if sig == signal.SIGTERM and failure == "term":
        raise PermissionError("synthetic-private-cleanup")
    if sig == signal.SIGKILL:
        raise PermissionError("synthetic-private-cleanup")
    if sig == 0 and failure == "probe_permission":
        raise PermissionError("synthetic-private-cleanup")
    if sig == 0 and failure == "probe_oserror":
        raise OSError("synthetic-private-cleanup")

with patch("subprocess.Popen", side_effect=launch), patch("os.killpg", side_effect=killpg), patch("time.sleep"):
    runpy.run_module("swu_checkin.notify", run_name="__main__")
"""
    env = {
        **os.environ,
        "SWUDK_STATE_DIR": str(tmp_path / "shared"),
        "SWUDK_NOTIFY_STATE_DIR": str(tmp_path / "private"),
        "SWUDK_TELEGRAM_BOT_TOKEN": "12345:synthetic",
        "SWUDK_NOTIFY_TARGET": target,
        "PYTHONPATH": str(Path(notify.__file__).resolve().parents[1]),
    }
    command = [sys.executable, "-c", source, failure]
    first = subprocess.run(command, env=env, capture_output=True, text=True, timeout=10)
    assert first.returncode == 1
    reason = "cleanup_timeout" if failure == "timeout" else "cleanup_error"
    assert f"reason={reason} outcome=unknown_after_send" in first.stderr
    assert first.stdout == ""
    assert len(first.stderr) < 256
    for secret in (target, message, "synthetic-private-cleanup", "Traceback"):
        assert secret not in first.stdout + first.stderr
    assert not (tmp_path / "private" / "notified-2026-09-17").exists()
    assert (tmp_path / "private" / "notify-attempt-2026-09-17").read_text() == "delivery_unverified\n"
    second = subprocess.run(command, env=env, capture_output=True, text=True, timeout=10)
    assert second.returncode == 1
    assert "reason=attempt_exists outcome=delivery_unverified" in second.stderr
    assert (tmp_path / "launches").read_text() == "launch\n"


@pytest.mark.parametrize("child_exit", [0, 7])
def test_dry_run_does_not_suppress_real_send(fake_cli, monkeypatch, tmp_path, child_exit):
    calls = fake_cli(f"import sys\nsys.exit({child_exit})\n")
    monkeypatch.setenv("SWUDK_NOTIFY_DRY_RUN", "1")
    assert notify.main() == (0 if child_exit == 0 else 1)
    assert not (tmp_path / "private" / "notified-2026-09-17").exists()
    assert not (tmp_path / "private" / "notify-attempt-2026-09-17").exists()
    monkeypatch.setenv("SWUDK_NOTIFY_DRY_RUN", "0")
    fake_cli("pass\n")
    assert notify.main() == 0
    assert len(calls) == 2


def test_dry_run_ignores_existing_real_markers(fake_cli, monkeypatch, tmp_path):
    calls = fake_cli("pass\n")
    for name in ["notified-2026-09-17", "notify-attempt-2026-09-17"]:
        (tmp_path / name).write_text("original")
    monkeypatch.setenv("SWUDK_NOTIFY_DRY_RUN", "1")
    assert notify.main() == 0
    assert len(calls) == 1
    assert all(p.read_text() == "original" for p in tmp_path.glob("*-2026-09-17"))


@pytest.mark.parametrize("value,expected", [(None, 120), ("30", 30), ("180", 180)])
def test_configurable_timeout(fake_cli, monkeypatch, value, expected):
    fake_cli("pass\n")
    if value is None:
        monkeypatch.delenv("SWUDK_NOTIFY_SEND_TIMEOUT", raising=False)
    else:
        monkeypatch.setenv("SWUDK_NOTIFY_SEND_TIMEOUT", value)
    process = Mock(wait=Mock(return_value=0))
    monkeypatch.setattr(notify.subprocess, "Popen", Mock(return_value=process))
    assert notify.main() == 0
    process.wait.assert_called_once_with(timeout=expected)


@pytest.mark.parametrize("value", ["0", "29", "181", "nan", "1.5", "synthetic-secret"])
def test_invalid_timeout_does_not_spawn_or_write(fake_cli, monkeypatch, tmp_path, capsys, value):
    calls = fake_cli("pass\n")
    monkeypatch.setenv("SWUDK_NOTIFY_SEND_TIMEOUT", value)
    assert notify.main() == 2
    assert not calls
    assert not list(tmp_path.glob("*-2026-09-17"))
    assert value not in capsys.readouterr().err


@pytest.mark.parametrize("bad_status", [b"[", b"[" * 1500 + b"]" * 1500, b"x" * 16385])
def test_untrusted_status_falls_back_to_fixed_message(tmp_path, bad_status):
    path = tmp_path / "status.json"
    path.write_bytes(bad_status)
    attempts, error = notify._load_status(path, "2026-09-17")
    assert not attempts and error


def test_shared_message_is_not_relayed(tmp_path):
    _write_status(tmp_path, message=SECRET)
    attempts, error = notify._load_status(tmp_path / "shared" / "status.json", "2026-09-17")
    assert not attempts and error
    assert SECRET not in notify._build_message(attempts, "2026-09-17", error)


@pytest.mark.skipif(os.name != "posix", reason="POSIX shared file types")
def test_non_regular_status_entries_are_rejected(tmp_path):
    path = tmp_path / "status.json"
    os.mkfifo(path)
    assert notify._load_status(path, "2026-09-17")[1]
    path.unlink()
    _write_status(tmp_path)
    path.symlink_to(tmp_path / "shared" / "status.json")
    assert notify._load_status(path, "2026-09-17")[1]
