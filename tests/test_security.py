import ast
import io
import json
from pathlib import Path
from unittest.mock import Mock

import pytest
import requests

from swu_checkin import cli, oauth_flow
from swu_checkin.auth import AuthError, AuthFailureReason
from swu_checkin.client import SessionExpiredError
from swu_checkin.get_info import (
    _get_token,
    debug_print,
    mask_sensitive_data,
    safe_print,
    validate_cas_callback_response,
    validate_idm_login_response,
)
from swu_checkin.service import CheckinService


def test_safe_print_suppresses_sensitive_values(capsys: pytest.CaptureFixture[str]):
    safe_print("获取到 token: abc123xyz")
    safe_print("ticket=ST-secret")
    safe_print("token 交换失败：HTTPError")
    safe_print("这是普通日志")

    output = capsys.readouterr().out
    assert "abc123xyz" not in output
    assert "ST-secret" not in output
    assert "token 交换失败：HTTPError" in output
    assert "普通日志" in output


def test_debug_mode_never_bypasses_sensitive_filter(
    monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
):
    monkeypatch.setenv("SWUDK_DEBUG_CREDENTIALS", "1")

    debug_print("普通诊断信息")
    debug_print("token=abc123")
    debug_print("password=secret")
    debug_print("回调 URL: https://example.invalid/?ticket=secret")

    output = capsys.readouterr().out
    assert "[DEBUG] 普通诊断信息" in output
    assert "abc123" not in output
    assert "secret" not in output
    assert "example.invalid" not in output


def test_debug_output_disabled_by_default(monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]):
    monkeypatch.delenv("SWUDK_DEBUG_CREDENTIALS", raising=False)

    debug_print("普通诊断信息")

    assert capsys.readouterr().out == ""


@pytest.mark.parametrize(
    ("value", "show_chars", "expected_prefix", "expected_suffix"),
    [
        ("abcdefghijklmnopqrstuvwxyz123456", 4, "ab", "56"),
        ("eyJhbGciOiJIUzI1NiJ9.payload", 8, "eyJh", "load"),
    ],
)
def test_mask_sensitive_data(value: str, show_chars: int, expected_prefix: str, expected_suffix: str):
    masked = mask_sensitive_data(value, show_chars=show_chars)

    assert masked.startswith(expected_prefix)
    assert masked.endswith(expected_suffix)
    assert "*" in masked
    assert masked != value


def test_short_and_empty_values_are_fully_masked():
    assert mask_sensitive_data("abc") == "****"
    assert mask_sensitive_data("") == "****"


@pytest.mark.parametrize(
    "url",
    [
        "https://uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize?ticket=ST-test",
        "https://uaaap.swu.edu.cn:443/cas/oauth2.0/callbackAuthorize?ticket=ST-test",
    ],
)
def test_ticket_bearing_swu_412_callback_is_accepted(url: str):
    response = Mock(status_code=412, url=url)

    validate_idm_login_response(response)

    response.raise_for_status.assert_not_called()


@pytest.mark.parametrize(
    "url",
    [
        "https://uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize",
        "http://uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize?ticket=ST-test",
        "https://example.invalid/cas/oauth2.0/callbackAuthorize?ticket=ST-test",
        "https://uaaap.swu.edu.cn.evil.example/cas/oauth2.0/callbackAuthorize?ticket=ST-test",
        "https://user:pass@uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize?ticket=ST-test",
        "https://uaaap.swu.edu.cn/unexpected?ticket=ST-test",
        "https://uaaap.swu.edu.cn:444/cas/oauth2.0/callbackAuthorize?ticket=ST-test",
        "https://uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize?ticket=one&ticket=two",
        "https://uaaap.swu.edu.cn/cas/oauth2.0/callbackAuthorize?ticket=ST-test#fragment",
    ],
)
def test_untrusted_or_ticketless_412_callback_is_rejected(url: str):
    response = Mock(status_code=412, url=url)
    response.raise_for_status.side_effect = requests.HTTPError("412")

    with pytest.raises(requests.HTTPError):
        validate_idm_login_response(response)


@pytest.mark.parametrize(
    "url",
    [
        "https://of.swu.edu.cn/&ticket=ST-test",
        "https://of.swu.edu.cn:443/&ticket=ST-test",
    ],
)
def test_ticket_bearing_swu_404_landing_page_is_accepted(url: str):
    response = Mock(status_code=404, url=url)

    validate_cas_callback_response(response)

    response.raise_for_status.assert_not_called()


@pytest.mark.parametrize(
    "url",
    [
        "https://of.swu.edu.cn/",
        "http://of.swu.edu.cn/&ticket=ST-test",
        "https://example.invalid/&ticket=ST-test",
        "https://of.swu.edu.cn.evil.example/&ticket=ST-test",
        "https://user:pass@of.swu.edu.cn/&ticket=ST-test",
        "https://of.swu.edu.cn/unexpected?ticket=ST-test",
        "https://of.swu.edu.cn/cas/oauth/callback?ticket=ST-test",
        "https://of.swu.edu.cn:444/&ticket=ST-test",
        "https://of.swu.edu.cn/&ticket=ST-test#fragment",
    ],
)
def test_untrusted_or_ticketless_404_landing_page_is_rejected(url: str):
    response = Mock(status_code=404, url=url)
    response.raise_for_status.side_effect = requests.HTTPError("404")

    with pytest.raises(requests.HTTPError):
        validate_cas_callback_response(response)


def test_login_exception_and_debug_output_never_leak_sensitive_values(
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
):
    secrets = [
        "username-secret",
        "password-secret",
        "token-secret",
        "ticket-secret",
        "state-secret",
        "captcha-secret",
        "oauth-code-secret",
    ]
    monkeypatch.setenv("SWUDK_DEBUG_CREDENTIALS", "1")
    error = oauth_flow.OAuthDiscoveryError(" ".join(secrets))
    monkeypatch.setattr("swu_checkin.get_info.discover_login_flow", Mock(side_effect=error))

    with pytest.raises(AuthError) as caught:
        _get_token(secrets[0], secrets[1], timeout=1, max_login_attempts=1)

    output = capsys.readouterr().out
    for secret in secrets:
        assert secret not in output
    assert "OAuthDiscoveryError" in output
    assert caught.value.reason is AuthFailureReason.OAUTH_FLOW_CHANGED
    assert all(secret not in str(caught.value) for secret in secrets)


def test_auth_response_stage_masks_ticket_and_query_values(
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
):
    monkeypatch.setenv("SWUDK_DEBUG_CREDENTIALS", "1")
    response = Mock(
        status_code=404,
        url="https://of.swu.edu.cn/&ticket=ST-sensitive-ticket",
    )

    debug_print(oauth_flow.describe_auth_response(response))

    output = capsys.readouterr().out
    assert "ST-sensitive-ticket" not in output
    assert "/<ticket-landing>" in output


def test_all_oauth_discovery_raises_use_fixed_enum_detail_and_safe_logging():
    src_dir = Path(__file__).resolve().parents[1] / "src" / "swu_checkin"
    allowed_details = set(oauth_flow.OAuthDiscoveryDetail.__members__)
    checked_raises = 0
    for path in sorted(src_dir.glob("*.py")):
        tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
        for node in ast.walk(tree):
            if (
                isinstance(node, ast.Raise)
                and isinstance(node.exc, ast.Call)
                and isinstance(node.exc.func, ast.Name)
                and node.exc.func.id == "OAuthDiscoveryError"
            ):
                checked_raises += 1
                detail_kws = [kw for kw in node.exc.keywords if kw.arg == "detail"]
                assert len(detail_kws) == 1, f"{path.name}:{node.lineno} missing detail= keyword"
                val = detail_kws[0].value
                assert (
                    isinstance(val, ast.Attribute)
                    and isinstance(val.value, ast.Name)
                    and val.value.id == "OAuthDiscoveryDetail"
                    and val.attr in allowed_details
                ), f"{path.name}:{node.lineno} must pass static OAuthDiscoveryDetail member"
    assert checked_raises >= 45

    login_tree = ast.parse((src_dir / "login.py").read_text(encoding="utf-8"))
    oauth_handlers = [
        node
        for node in ast.walk(login_tree)
        if isinstance(node, ast.ExceptHandler)
        and isinstance(node.type, ast.Name)
        and node.type.id == "OAuthDiscoveryError"
    ]
    assert len(oauth_handlers) == 2
    for handler in oauth_handlers:
        for inner in ast.walk(handler):
            if isinstance(inner, ast.Call) and isinstance(inner.func, ast.Name):
                assert inner.func.id not in {"str", "repr"}
            if handler.name and isinstance(inner, ast.FormattedValue):
                assert not (isinstance(inner.value, ast.Name) and inner.value.id == handler.name)
                if isinstance(inner.value, ast.Attribute) and isinstance(inner.value.value, ast.Name):
                    assert not (inner.value.value.id == handler.name and inner.value.attr == "args")


def test_auth_token_canary_never_leaks_across_cli_service_or_debug_mode(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
    capsys: pytest.CaptureFixture[str],
):
    canary = "canary-fighter-auth-token-9f8e7d6c5b"
    monkeypatch.setenv("SWUDK_DEBUG_CREDENTIALS", "1")
    monkeypatch.setenv("SWUDK_USERNAME", "20260000000")
    monkeypatch.delenv("SWUDK_PASSWORD", raising=False)
    monkeypatch.setenv("SWUDK_AUTH_TOKEN", canary)
    monkeypatch.setenv("SWUDK_LOCK_FILE", str(tmp_path / "checkin.lock"))
    monkeypatch.delenv("SWUDK_PROBE_ONLY", raising=False)
    monkeypatch.delenv("SWUDK_STATUS_FILE", raising=False)

    # 1. Service diagnostics on expiry fallback and malformed token
    diagnostics: list[str] = []
    stale_client = Mock()
    stale_client.get_student_id.side_effect = SessionExpiredError(canary)
    store = Mock()
    store.get.return_value = None
    service = CheckinService(
        auth_token=canary,
        token_provider=Mock(side_effect=AuthError(AuthFailureReason.CREDENTIAL_REJECTED)),
        client_factory=lambda *_args: stale_client,
        token_store=store,
        diagnostic=diagnostics.append,
    )
    assert service.run_checkin("20260000000", "password", max_attempts=1).status == "login_failed"
    assert all(canary not in message for message in diagnostics)

    bad_canary = f"{canary}\nX-Injected: 1"
    malformed_diagnostics: list[str] = []
    malformed_service = CheckinService(
        auth_token=bad_canary,
        token_store=store,
        diagnostic=malformed_diagnostics.append,
    )
    assert malformed_service.run_checkin("20260000000", "password", max_attempts=1).status == "data_error"
    assert all(canary not in message for message in malformed_diagnostics)

    # 2. CLI run --json / probe --json / doctor when unexpected exception carries canary
    monkeypatch.setattr(cli, "run_checkin", lambda *_args, **_kwargs: (_ for _ in ()).throw(RuntimeError(canary)))
    assert cli.main(["run", "--json"]) == 1
    captured = capsys.readouterr()
    assert json.loads(captured.out)["status"] == "data_error"
    assert canary not in captured.out + captured.err

    monkeypatch.setattr(cli, "run_probe", lambda *_args, **_kwargs: (_ for _ in ()).throw(RuntimeError(canary)))
    assert cli.main(["probe", "--json"]) == 1
    captured = capsys.readouterr()
    assert json.loads(captured.out)["status"] == "data_error"
    assert canary not in captured.out + captured.err

    class FailingDoctorService:
        def __init__(self, *, timeout, auth_token=None):
            _ = timeout, auth_token

        def diagnose(self, *_args, **_kwargs):
            raise RuntimeError(canary)

        def import_auth_token(self, *_args, **_kwargs):
            raise RuntimeError(canary)

    monkeypatch.setattr(cli, "CheckinService", FailingDoctorService)
    assert cli.main(["doctor"]) == 1
    captured = capsys.readouterr()
    assert canary not in captured.out + captured.err

    monkeypatch.setattr(cli.sys, "stdin", io.StringIO(f"{canary}\n"))
    assert cli.main(["import-token", "--stdin"]) == 1
    captured = capsys.readouterr()
    assert canary not in captured.out + captured.err
