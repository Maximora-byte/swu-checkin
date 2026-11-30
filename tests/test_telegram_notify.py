import json
from unittest.mock import Mock

import pytest

from swu_checkin import telegram_notify


@pytest.fixture
def transport(monkeypatch):
    monkeypatch.setenv("SWUDK_TELEGRAM_BOT_TOKEN", "12345:synthetic")
    monkeypatch.setenv("SWUDK_NOTIFY_TARGET", "-10012345")
    monkeypatch.setenv("SWUDK_TELEGRAM_BODY", "synthetic message")
    monkeypatch.delenv("SWUDK_NOTIFY_DRY_RUN", raising=False)
    session = Mock()
    response = session.getresponse.return_value
    response.status = 200
    response.read.return_value = b'{"ok":true}'
    factory = Mock(return_value=session)
    monkeypatch.setattr(telegram_notify.http.client, "HTTPSConnection", factory)
    return factory, session


def test_private_https_send(transport):
    factory, session = transport
    assert telegram_notify.main() == 0
    factory.assert_called_once_with("api.telegram.org", timeout=30)
    method, path, body, headers = session.request.call_args.args
    assert (method, path) == ("POST", "/bot12345:synthetic/sendMessage")
    assert json.loads(body) == {"chat_id": "-10012345", "text": "synthetic message"}
    assert headers["Content-Type"] == "application/json"
    session.close.assert_called_once()


@pytest.mark.parametrize(
    "status,payload",
    [(302, b""), (200, b'{"ok":false}'), (200, b"x" * 65537)],
    ids=["redirect", "api-error", "oversized"],
)
def test_telegram_rejects_redirect_failure_and_oversize_without_retry(transport, status, payload):
    factory, session = transport
    session.getresponse.return_value.status = status
    session.getresponse.return_value.read.return_value = payload
    assert telegram_notify.main() == 1
    assert factory.call_count == session.request.call_count == 1


def test_dry_run_and_invalid_token_do_not_connect(transport, monkeypatch):
    factory, _ = transport
    monkeypatch.setenv("SWUDK_NOTIFY_DRY_RUN", "1")
    assert telegram_notify.main() == 0
    monkeypatch.setenv("SWUDK_TELEGRAM_BOT_TOKEN", "/invalid")
    assert telegram_notify.main() == 2
    factory.assert_not_called()
