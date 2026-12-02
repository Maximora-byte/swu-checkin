import io
import json

import pytest

from swu_checkin import cli
from swu_checkin.api_models import StudentProfile
from swu_checkin.auth import AuthError, AuthFailureReason
from swu_checkin.models import CheckinResult
from swu_checkin.service import DoctorReport
from swu_checkin.status import CheckinStatus
from swu_checkin.storage import record_run_status
from swu_checkin.token_store import TokenStoreError


def _result(status: CheckinStatus, *, mode: str) -> CheckinResult:
    return CheckinResult.from_status(status, attempts=1, duration_ms=0, mode=mode)


@pytest.fixture(autouse=True)
def clean_environment(monkeypatch: pytest.MonkeyPatch, tmp_path):
    monkeypatch.delenv("SWUDK_USERNAME", raising=False)
    monkeypatch.delenv("SWUDK_PASSWORD", raising=False)
    monkeypatch.delenv("SWUDK_AUTH_TOKEN", raising=False)
    monkeypatch.delenv("SWUDK_PROBE_ONLY", raising=False)
    monkeypatch.delenv("SWUDK_STATUS_FILE", raising=False)
    monkeypatch.setenv("SWUDK_LOCK_FILE", str(tmp_path / "checkin.lock"))


def test_setup_uses_complete_read_only_diagnostics_and_never_prints_password(monkeypatch, capsys):
    password = "never-print-this-password"
    calls = []

    class FakeService:
        def __init__(self, *, timeout):
            assert timeout == 10

        def diagnose(self, username, supplied_password, *, read_token_cache, write_token_cache):
            assert read_token_cache is False
            assert write_token_cache is False
            calls.append((username, supplied_password))
            return DoctorReport(True, True, True, True, True)

    monkeypatch.setattr("builtins.input", lambda _prompt: "student")
    monkeypatch.setattr(cli, "getpass", lambda _prompt: password)
    monkeypatch.setattr(cli, "CheckinService", FakeService)
    monkeypatch.setattr(cli, "run_probe", lambda *_args, **_kwargs: pytest.fail("setup must use complete diagnostics"))
    monkeypatch.setattr(cli, "run_checkin", lambda *_args, **_kwargs: pytest.fail("setup must not check in"))

    assert cli.main(["setup"]) == 0

    captured = capsys.readouterr()
    assert calls == [("student", password)]
    assert "配置验证成功" in captured.out
    assert password not in captured.out + captured.err


def test_setup_unexpected_error_does_not_leak_password(monkeypatch, capsys):
    password = "never-print-this-password"
    monkeypatch.setattr("builtins.input", lambda _prompt: "student")
    monkeypatch.setattr(cli, "getpass", lambda _prompt: password)

    class FailingService:
        def __init__(self, *, timeout):
            assert timeout == 10

        def diagnose(self, *_args, **_kwargs):
            raise RuntimeError(password)

    monkeypatch.setattr(cli, "CheckinService", FailingService)

    assert cli.main(["setup"]) == 1

    captured = capsys.readouterr()
    assert password not in captured.out + captured.err
    assert "RuntimeError" in captured.err


@pytest.mark.parametrize("failed_index", range(5))
def test_setup_requires_every_read_only_diagnostic(monkeypatch, failed_index, capsys):
    checks = [True, True, True, True, True]
    checks[failed_index] = False

    class FakeService:
        def __init__(self, *, timeout):
            assert timeout == 10

        def diagnose(self, *_args, **_kwargs):
            return DoctorReport(*checks)

    monkeypatch.setattr("builtins.input", lambda _prompt: "student")
    monkeypatch.setattr(cli, "getpass", lambda _prompt: "password")
    monkeypatch.setattr(cli, "CheckinService", FakeService)

    assert cli.main(["setup"]) == 1
    assert "配置验证失败" in capsys.readouterr().out


def test_doctor_uses_read_only_service_and_prints_seven_checks(monkeypatch, capsys):
    class FakeService:
        def __init__(self, *, timeout):
            assert timeout == 10

        def diagnose(self, username, password, *, read_token_cache, write_token_cache):
            assert read_token_cache is False
            assert write_token_cache is False
            assert (username, password) == ("student", "password")
            return DoctorReport(True, True, True, True, True)

    monkeypatch.setenv("SWUDK_USERNAME", "student")
    monkeypatch.setenv("SWUDK_PASSWORD", "password")
    monkeypatch.setattr(cli, "CheckinService", FakeService)
    monkeypatch.setattr(cli, "run_checkin", lambda *_args, **_kwargs: pytest.fail("doctor must not check in"))

    assert cli.main(["doctor"]) == 0

    output = capsys.readouterr().out
    for label in (
        "Runtime",
        "Credentials",
        "SWU Authentication",
        "Leave API",
        "Student Profile",
        "Dormitory Schema",
        "Check-in API",
    ):
        assert label in output
    assert output.count("✓") == 7


def test_status_reads_local_file_without_network(monkeypatch, tmp_path, capsys):
    status_file = tmp_path / "status.json"
    record_run_status(str(status_file), CheckinStatus.SUCCESS)
    monkeypatch.setattr(cli, "run_checkin", lambda *_args, **_kwargs: pytest.fail("status must not use network"))
    monkeypatch.setattr(cli, "run_probe", lambda *_args, **_kwargs: pytest.fail("status must not use network"))
    monkeypatch.setattr(cli, "CheckinService", lambda *_args, **_kwargs: pytest.fail("status must not use service"))

    assert cli.main(["status", "--file", str(status_file)]) == 0

    output = capsys.readouterr().out
    assert "结果：成功" in output
    assert "[1] 签到成功" in output


def test_run_subcommand_reuses_formal_checkin_path(monkeypatch):
    calls = []
    monkeypatch.setenv("SWUDK_USERNAME", "student")
    monkeypatch.setenv("SWUDK_PASSWORD", "password")
    monkeypatch.setattr(
        cli,
        "run_checkin",
        lambda *args, **kwargs: calls.append((args, kwargs)) or _result(CheckinStatus.SUCCESS, mode="checkin"),
    )

    assert cli.main(["run"]) == 0
    assert calls and calls[0][0] == ("student", "password", 10)


def test_probe_only_environment_rejects_explicit_run_without_execution(monkeypatch, capsys):
    monkeypatch.setenv("SWUDK_PROBE_ONLY", "1")
    monkeypatch.setattr(cli, "run_checkin", lambda *_args, **_kwargs: pytest.fail("run must be blocked"))
    monkeypatch.setattr(cli, "run_probe", lambda *_args, **_kwargs: pytest.fail("run must not be downgraded"))

    assert cli.main(["run"]) != 0

    captured = capsys.readouterr()
    assert "拒绝执行正式签到" in captured.err


def test_probe_subcommand_reuses_read_only_path(monkeypatch):
    calls = []
    monkeypatch.setenv("SWUDK_USERNAME", "student")
    monkeypatch.setenv("SWUDK_PASSWORD", "password")
    monkeypatch.setattr(
        cli,
        "run_probe",
        lambda *args, **_kwargs: calls.append(args) or _result(CheckinStatus.PROBE_PENDING, mode="probe"),
    )
    monkeypatch.setattr(cli, "run_checkin", lambda *_args, **_kwargs: pytest.fail("probe must not check in"))

    assert cli.main(["probe"]) == 0
    assert calls == [("student", "password", 10)]


@pytest.mark.parametrize(("command", "mode"), [("run", "checkin"), ("probe", "probe")])
def test_subcommand_json_keeps_schema_v1(monkeypatch, capsys, command, mode):
    monkeypatch.setenv("SWUDK_USERNAME", "student")
    monkeypatch.setenv("SWUDK_PASSWORD", "password")
    result = _result(CheckinStatus.SUCCESS if mode == "checkin" else CheckinStatus.PROBE_PENDING, mode=mode)
    monkeypatch.setattr(cli, "run_checkin" if mode == "checkin" else "run_probe", lambda *_args, **_kwargs: result)

    assert cli.main([command, "--json"]) == 0

    payload = json.loads(capsys.readouterr().out)
    assert set(payload) == {"schema_version", "mode", "status", "code", "message", "attempts", "duration_ms"}
    assert payload["schema_version"] == 1
    assert payload["mode"] == mode


@pytest.mark.parametrize("command", ["setup", "doctor", "status", "probe", "import-token", "clear-token"])
def test_non_formal_commands_never_construct_runtime_lock(monkeypatch, tmp_path, command):
    monkeypatch.setattr(cli.formal_execution, "RuntimeLock", lambda: pytest.fail(f"{command} must remain unlocked"))
    monkeypatch.setattr(cli, "_setup", lambda: 0)
    monkeypatch.setattr(cli, "_doctor", lambda: 0)
    monkeypatch.setattr(cli, "_status", lambda _path: 0)
    monkeypatch.setattr(cli, "_import_token", lambda *, from_stdin: 0)
    monkeypatch.setattr(cli, "_clear_token", lambda: 0)
    monkeypatch.setenv("SWUDK_USERNAME", "student")
    monkeypatch.setenv("SWUDK_PASSWORD", "password")
    monkeypatch.setattr(
        cli,
        "run_probe",
        lambda *_args, **_kwargs: _result(CheckinStatus.PROBE_PENDING, mode="probe"),
    )

    arguments = ["status", "--file", str(tmp_path / "status.json")] if command == "status" else [command]
    assert cli.main(arguments) == 0


def test_probe_only_environment_keeps_legacy_path_unlocked(monkeypatch):
    monkeypatch.setenv("SWUDK_PROBE_ONLY", "1")
    monkeypatch.setenv("SWUDK_USERNAME", "student")
    monkeypatch.setenv("SWUDK_PASSWORD", "password")
    monkeypatch.setattr(
        cli.formal_execution, "RuntimeLock", lambda: pytest.fail("SWUDK_PROBE_ONLY path must remain unlocked")
    )
    monkeypatch.setattr(
        cli,
        "run_probe",
        lambda *_args, **_kwargs: _result(CheckinStatus.PROBE_PENDING, mode="probe"),
    )

    assert cli.main([]) == 0


def test_env_auth_token_without_password_skips_getpass_on_run_probe_and_doctor(monkeypatch, capsys):
    token = "env-supplied-token-secret"
    monkeypatch.setenv("SWUDK_USERNAME", "student")
    monkeypatch.setenv("SWUDK_AUTH_TOKEN", token)
    monkeypatch.setattr(cli, "getpass", lambda _prompt: pytest.fail("getpass must not be called when token is set"))

    run_calls = []
    probe_calls = []
    doctor_calls = []

    monkeypatch.setattr(
        cli,
        "run_checkin",
        lambda *args, **kwargs: run_calls.append((args, kwargs)) or _result(CheckinStatus.SUCCESS, mode="checkin"),
    )
    monkeypatch.setattr(
        cli,
        "run_probe",
        lambda *args, **kwargs: (
            probe_calls.append((args, kwargs)) or _result(CheckinStatus.PROBE_PENDING, mode="probe")
        ),
    )

    class FakeService:
        def __init__(self, *, timeout, auth_token=None):
            assert timeout == 10
            doctor_calls.append(auth_token)

        def diagnose(self, username, password, *, read_token_cache, write_token_cache):
            assert (username, password) == ("student", "")
            assert read_token_cache is False
            assert write_token_cache is False
            return DoctorReport(True, True, True, True, True)

    monkeypatch.setattr(cli, "CheckinService", FakeService)

    assert cli.main(["run"]) == 0
    assert cli.main(["probe"]) == 0
    assert cli.main(["doctor"]) == 0

    assert run_calls and run_calls[0][0] == ("student", "", 10)
    assert run_calls[0][1]["auth_token"] == token
    assert probe_calls == [(("student", "", 10), {"auth_token": token})]
    assert doctor_calls == [token]
    captured = capsys.readouterr()
    assert token not in captured.out + captured.err


def test_missing_username_still_prompts_when_env_auth_token_is_set(monkeypatch):
    monkeypatch.setenv("SWUDK_AUTH_TOKEN", "env-supplied-token")
    monkeypatch.setattr("builtins.input", lambda _prompt: "prompted-student")
    monkeypatch.setattr(cli, "getpass", lambda _prompt: pytest.fail("getpass must not be called"))
    calls = []
    monkeypatch.setattr(
        cli,
        "run_probe",
        lambda *args, **kwargs: calls.append((args, kwargs)) or _result(CheckinStatus.PROBE_PENDING, mode="probe"),
    )

    assert cli.main(["probe"]) == 0
    assert calls == [(("prompted-student", "", 10), {"auth_token": "env-supplied-token"})]


def test_import_token_interactive_saves_without_lock_status_or_token_leak(monkeypatch, tmp_path, capsys):
    token = "secret-interactive-token-123"
    status_file = tmp_path / "status.json"
    monkeypatch.setenv("SWUDK_USERNAME", "student")
    monkeypatch.setenv("SWUDK_STATUS_FILE", str(status_file))
    monkeypatch.setattr(cli.formal_execution, "RuntimeLock", lambda: pytest.fail("import-token must remain unlocked"))
    monkeypatch.setattr(cli, "getpass", lambda _prompt: token)
    imported = []

    class FakeService:
        def __init__(self, *, timeout):
            assert timeout == 10

        def import_auth_token(self, username, supplied_token):
            imported.append((username, supplied_token))
            return StudentProfile(username)

    monkeypatch.setattr(cli, "CheckinService", FakeService)

    assert cli.main(["import-token"]) == 0

    captured = capsys.readouterr()
    assert imported == [("student", token)]
    assert "认证令牌已验证并保存至受保护缓存。" in captured.out
    assert token not in captured.out + captured.err
    assert not status_file.exists()


def test_import_token_stdin_reads_single_line_without_getpass(monkeypatch, capsys):
    token = "secret-stdin-token-456"
    monkeypatch.setenv("SWUDK_USERNAME", "student")
    monkeypatch.setattr(cli, "getpass", lambda _prompt: pytest.fail("--stdin must not call getpass"))
    monkeypatch.setattr(cli.sys, "stdin", io.StringIO(f"{token}\r\nsecond-line\n"))
    imported = []

    class FakeService:
        def __init__(self, *, timeout):
            assert timeout == 10

        def import_auth_token(self, username, supplied_token):
            imported.append((username, supplied_token))
            return StudentProfile(username)

    monkeypatch.setattr(cli, "CheckinService", FakeService)

    assert cli.main(["import-token", "--stdin"]) == 0

    captured = capsys.readouterr()
    assert imported == [("student", token)]
    assert token not in captured.out + captured.err


def test_import_token_rejects_cli_token_flag(capsys):
    with pytest.raises(SystemExit) as caught:
        cli.main(["import-token", "--token", "unsafe-argv-token"])

    assert caught.value.code == 2
    captured = capsys.readouterr()
    assert "unsafe-argv-token" not in captured.out
    assert "--token" in captured.err


@pytest.mark.parametrize("command", ["import-token", "clear-token"])
@pytest.mark.parametrize("legacy_flag", ["--json", "--probe"])
def test_token_commands_reject_legacy_flags(capsys, command: str, legacy_flag: str):
    with pytest.raises(SystemExit) as caught:
        cli.main([legacy_flag, command])

    assert caught.value.code == 2
    assert "不支持旧式 --json/--probe 选项" in capsys.readouterr().err


@pytest.mark.parametrize(
    ("username", "stdin_text"),
    [
        ("", "valid-token\n"),
        ("student", "\n"),
    ],
)
def test_import_token_rejects_empty_username_or_token(monkeypatch, capsys, username: str, stdin_text: str):
    monkeypatch.setenv("SWUDK_USERNAME", username)
    monkeypatch.setattr("builtins.input", lambda _prompt: pytest.fail("--stdin must not prompt username via input()"))
    monkeypatch.setattr(cli.sys, "stdin", io.StringIO(stdin_text))
    monkeypatch.setattr(cli, "CheckinService", lambda *_args, **_kwargs: pytest.fail("must not call service"))

    assert cli.main(["import-token", "--stdin"]) == 1
    assert capsys.readouterr().err.strip() != ""


def test_import_token_interactive_rejects_empty_username(monkeypatch, capsys):
    monkeypatch.setattr("builtins.input", lambda _prompt: "")
    monkeypatch.setattr(cli, "getpass", lambda _prompt: pytest.fail("must not prompt token when username is empty"))
    monkeypatch.setattr(cli, "CheckinService", lambda *_args, **_kwargs: pytest.fail("must not call service"))

    assert cli.main(["import-token"]) == 1
    assert capsys.readouterr().err.strip() != ""


def test_clear_token_rejects_empty_username(monkeypatch, capsys):
    monkeypatch.setattr("builtins.input", lambda _prompt: "")
    monkeypatch.setattr(cli, "TokenStore", lambda *_args, **_kwargs: pytest.fail("must not call TokenStore"))

    assert cli.main(["clear-token"]) == 1
    assert capsys.readouterr().err.strip() != ""


def test_whitespace_env_auth_token_is_passed_through_to_fail_closed(monkeypatch):
    monkeypatch.setenv("SWUDK_USERNAME", "student")
    monkeypatch.setenv("SWUDK_AUTH_TOKEN", "   ")
    monkeypatch.setattr(cli, "getpass", lambda _prompt: pytest.fail("getpass must not be called"))
    calls = []
    monkeypatch.setattr(
        cli,
        "run_probe",
        lambda *args, **kwargs: calls.append((args, kwargs)) or _result(CheckinStatus.DATA_ERROR, mode="probe"),
    )

    assert cli.main(["probe"]) == 1
    assert calls == [(("student", "", 10), {"auth_token": "   "})]


@pytest.mark.parametrize(
    "error",
    [
        AuthError(AuthFailureReason.TOKEN_EXCHANGE_FAILED),
        TokenStoreError("secret-token-leak-check"),
        RuntimeError("secret-token-leak-check"),
    ],
)
def test_import_token_errors_never_leak_token_or_payload(monkeypatch, capsys, error: Exception):
    token = "secret-token-leak-check"
    monkeypatch.setenv("SWUDK_USERNAME", "student")
    monkeypatch.setattr(cli, "getpass", lambda _prompt: token)

    class FailingService:
        def __init__(self, *, timeout):
            assert timeout == 10

        def import_auth_token(self, _username, _token):
            raise error

    monkeypatch.setattr(cli, "CheckinService", FailingService)

    assert cli.main(["import-token"]) == 1

    captured = capsys.readouterr()
    assert token not in captured.out + captured.err
    assert captured.err.strip() != ""
    if type(error) is RuntimeError:
        assert "RuntimeError" in captured.err


def test_clear_token_deletes_cached_token_without_lock_or_status(monkeypatch, tmp_path, capsys):
    status_file = tmp_path / "status.json"
    monkeypatch.setenv("SWUDK_USERNAME", "student")
    monkeypatch.setenv("SWUDK_STATUS_FILE", str(status_file))
    monkeypatch.setattr(cli.formal_execution, "RuntimeLock", lambda: pytest.fail("clear-token must remain unlocked"))
    deleted = []

    class FakeTokenStore:
        def delete(self, username):
            deleted.append(username)

    monkeypatch.setattr(cli, "TokenStore", FakeTokenStore)

    assert cli.main(["clear-token"]) == 0

    captured = capsys.readouterr()
    assert deleted == ["student"]
    assert "已清除本地认证令牌缓存。" in captured.out
    assert not status_file.exists()


def test_clear_token_reports_store_error_safely(monkeypatch, capsys):
    monkeypatch.setenv("SWUDK_USERNAME", "student")

    class FailingTokenStore:
        def delete(self, _username):
            raise TokenStoreError("sensitive-internal-detail")

    monkeypatch.setattr(cli, "TokenStore", FailingTokenStore)

    assert cli.main(["clear-token"]) == 1

    captured = capsys.readouterr()
    assert "sensitive-internal-detail" not in captured.out + captured.err
    assert captured.err.strip() != ""
