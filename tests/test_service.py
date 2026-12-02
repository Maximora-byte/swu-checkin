from unittest.mock import ANY, Mock, call

import pytest
import requests

from swu_checkin.api_models import ApiSchemaError, DormitoryInfo, LeaveRecords, StudentProfile, Transition
from swu_checkin.auth import AuthError, AuthFailureReason
from swu_checkin.cache import CheckinContext
from swu_checkin.client import SessionExpiredError
from swu_checkin.service import CheckinService, _AttemptOutcome, build_checkin_payload
from swu_checkin.status import CheckinStatus
from swu_checkin.token_store import TokenStoreError


def _empty_token_store() -> Mock:
    store = Mock()
    store.get.return_value = None
    return store


def _http_error(status_code: int) -> requests.HTTPError:
    response = requests.Response()
    response.status_code = status_code
    return requests.HTTPError(response=response)


@pytest.mark.parametrize(
    ("outcomes", "expected", "attempts"),
    [
        (
            [
                _AttemptOutcome(CheckinStatus.DATA_ERROR, True),
                _AttemptOutcome(CheckinStatus.DATA_ERROR, True),
                _AttemptOutcome(CheckinStatus.SUCCESS, False),
            ],
            "success",
            3,
        ),
        ([_AttemptOutcome(CheckinStatus.DATA_ERROR, True)] * 3, "data_error", 3),
    ],
)
def test_retry_result_tracks_attempts_without_real_sleep(outcomes, expected, attempts):
    sleep = Mock()
    diagnostics = Mock()
    times = iter([10.0, 10.25])
    service = CheckinService(sleep=sleep, clock=lambda: next(times), diagnostic=diagnostics)
    service._check_in_attempt = Mock(side_effect=outcomes)

    result = service.run_checkin("student", "password", max_attempts=3, retry_delay=8)

    assert result.status == expected
    assert result.attempts == attempts
    assert result.duration_ms == 250
    assert sleep.call_args_list == [call(8), call(16)]


@pytest.mark.parametrize(
    "reason",
    [
        AuthFailureReason.CREDENTIAL_REJECTED,
        AuthFailureReason.CAPTCHA_FAILED,
        AuthFailureReason.LOGIN_PAGE_CHANGED,
        AuthFailureReason.OAUTH_FLOW_CHANGED,
        AuthFailureReason.TICKET_FAILED,
        AuthFailureReason.TOKEN_EXCHANGE_FAILED,
        AuthFailureReason.UNKNOWN,
    ],
)
def test_non_retryable_auth_failures_stop_after_one_outer_attempt(reason: AuthFailureReason):
    login = Mock(side_effect=AuthError(reason))
    sleep = Mock()
    service = CheckinService(token_provider=login, token_store=_empty_token_store(), sleep=sleep)

    result = service.run_checkin("student", "password", max_attempts=3, retry_delay=8)

    assert result.attempts == 1
    assert result.code == int(
        CheckinStatus.LOGIN_FAILED
        if reason
        in {
            AuthFailureReason.CREDENTIAL_REJECTED,
            AuthFailureReason.CAPTCHA_FAILED,
        }
        else CheckinStatus.DATA_ERROR
    )
    login.assert_called_once_with("student", "password", 10)
    sleep.assert_not_called()


def test_auth_network_failure_retries_to_configured_maximum():
    login = Mock(side_effect=AuthError(AuthFailureReason.NETWORK_ERROR))
    sleep = Mock()
    service = CheckinService(token_provider=login, token_store=_empty_token_store(), sleep=sleep)

    result = service.run_checkin("student", "password", max_attempts=3, retry_delay=4)

    assert result.status == "data_error"
    assert result.attempts == 3
    assert login.call_count == 3
    assert sleep.call_args_list == [call(4), call(8)]


def _runtime_service(client: Mock, *, sleep: Mock) -> CheckinService:
    return CheckinService(
        token_provider=Mock(return_value="token"),
        client_factory=Mock(return_value=client),
        token_store=_empty_token_store(),
        sleep=sleep,
    )


def _runtime_client() -> Mock:
    client = Mock()
    client.get_student_id.return_value = "student"
    client.get_leave_record_set.return_value = LeaveRecords.from_items([])
    client.get_transition.return_value = None
    return client


def test_no_task_remains_retryable():
    client = _runtime_client()
    sleep = Mock()
    service = _runtime_service(client, sleep=sleep)

    result = service.run_checkin("student", "password", max_attempts=3, retry_delay=2)

    assert result.status == "no_task"
    assert result.attempts == 3
    assert sleep.call_args_list == [call(2), call(4)]


@pytest.mark.parametrize(
    "error",
    [
        requests.Timeout("timeout"),
        requests.ConnectionError("connection reset"),
        _http_error(503),
    ],
)
def test_transient_business_transport_failure_retries(error: requests.RequestException):
    client = _runtime_client()
    client.get_leave_record_set.side_effect = error
    sleep = Mock()
    service = _runtime_service(client, sleep=sleep)

    result = service.run_checkin("student", "password", max_attempts=3, retry_delay=3)

    assert result.status == "data_error"
    assert result.attempts == 3
    assert sleep.call_args_list == [call(3), call(6)]


def test_malformed_business_schema_is_not_retried():
    client = _runtime_client()
    client.get_leave_record_set.side_effect = ApiSchemaError("malformed")
    sleep = Mock()
    service = _runtime_service(client, sleep=sleep)

    result = service.run_checkin("student", "password", max_attempts=3, retry_delay=3)

    assert result.status == "data_error"
    assert result.attempts == 1
    client.get_leave_record_set.assert_called_once_with()
    sleep.assert_not_called()


def test_non_transient_business_http_error_is_not_retried():
    client = _runtime_client()
    client.get_leave_record_set.side_effect = _http_error(400)
    sleep = Mock()
    service = _runtime_service(client, sleep=sleep)

    result = service.run_checkin("student", "password", max_attempts=3, retry_delay=3)

    assert result.status == "data_error"
    assert result.attempts == 1
    sleep.assert_not_called()


def test_probe_result_is_single_attempt_and_non_negative_duration():
    times = iter([4.0, 3.5])
    service = CheckinService(clock=lambda: next(times))
    service.probe_once = Mock(return_value=CheckinStatus.PROBE_PENDING)

    result = service.run_probe("student", "password")

    assert result.mode == "probe"
    assert result.status == "probe_pending"
    assert result.attempts == 1
    assert result.duration_ms == 0


def test_payload_fields_and_values_remain_unchanged(monkeypatch):
    monkeypatch.setattr("swu_checkin.service.today_shanghai", lambda: "2026-09-18")
    monkeypatch.setattr("swu_checkin.service.epoch_milliseconds", lambda: 123456789)
    ctx = CheckinContext(
        student_id="20260000000",
        building="橘园",
        room="001",
        latitude=29.0,
        longitude=106.0,
        transition={"formId": "form-1", "id": "record-1"},
    )

    assert build_checkin_payload(ctx) == {
        "id": "record-1",
        "formId": "form-1",
        "tsrq": "2026-09-18",
        "xh": "20260000000",
        "qdsj": ["21:00", "23:30"],
        "qsqddd": "橘园",
        "qdbj": "001",
        "qddz": {
            "latitude": 29.0,
            "longitude": 106.0,
            "address": "橘园",
            "netType": "wifi",
            "operatorType": "unknown",
            "imei": "imei",
            "time": 123456789,
            "provider": "lbs",
            "isFromMock": False,
            "isGpsEnabled": True,
            "isWifiEnabled": True,
            "isMobileEnabled": False,
            "isOffset": True,
            "cityAdCode": "023",
            "districtAdCode": "500109",
            "isArea": True,
            "tip": "当前在签到范围内",
        },
    }


def test_doctor_diagnostics_are_read_only_and_never_submit():
    client = Mock()
    client.get_student_id.return_value = "20260000000"
    client.get_leave_record_set.return_value = LeaveRecords.from_items([])
    client.get_student_profile.return_value = StudentProfile("20260000000")
    client.get_dormitory_info.return_value = DormitoryInfo(29.0, 106.0, "building", "room")
    client.get_transition.return_value = None
    service = CheckinService(
        token_provider=lambda *_args: "token",
        client_factory=lambda *_args: client,
        token_store=_empty_token_store(),
    )

    report = service.diagnose("20260000000", "password")

    assert report.authentication is True
    assert report.leave_policy is True
    assert report.student_profile is True
    assert report.dormitory_schema is True
    assert report.checkin_api is True
    client.submit_checkin_form.assert_not_called()


def test_doctor_accepts_active_valid_leave_without_submit():
    client = Mock()
    client.get_student_id.return_value = "20260000000"
    client.get_leave_record_set.return_value = LeaveRecords.from_items(
        [{"lcztmc": "已同意", "kssj": "2000-01-01 00:00", "jssj": "2100-01-01 00:00"}]
    )
    client.get_student_profile.return_value = StudentProfile("20260000000")
    client.get_dormitory_info.return_value = DormitoryInfo(29.0, 106.0, "building", "room")
    client.get_transition.return_value = None
    service = CheckinService(
        token_provider=lambda *_args: "token",
        client_factory=lambda *_args: client,
        token_store=_empty_token_store(),
    )

    report = service.diagnose("20260000000", "password")

    assert report.leave_policy is True
    client.submit_checkin_form.assert_not_called()


def test_doctor_rejects_unknown_leave_policy_without_submit():
    client = Mock()
    client.get_student_id.return_value = "20260000000"
    client.get_leave_record_set.return_value = LeaveRecords.from_items([None])
    client.get_student_profile.return_value = StudentProfile("20260000000")
    client.get_dormitory_info.return_value = DormitoryInfo(29.0, 106.0, "building", "room")
    client.get_transition.return_value = None
    service = CheckinService(
        token_provider=lambda *_args: "token",
        client_factory=lambda *_args: client,
        token_store=_empty_token_store(),
    )

    report = service.diagnose("20260000000", "password")

    assert report.leave_policy is False
    client.submit_checkin_form.assert_not_called()


def _pending_client_for(student_id: str = "20260000000") -> Mock:
    client = Mock()
    client.get_student_id.return_value = student_id
    client.get_leave_record_set.return_value = LeaveRecords.from_items([])
    client.get_dormitory_info.return_value = DormitoryInfo(29.0, 106.0, "building", "room")
    client.get_transition.return_value = Transition("record", "form", "未签到")
    client.submit_checkin_form.return_value = {"code": 200}
    return client


@pytest.mark.parametrize("password", ["", "password"])
@pytest.mark.parametrize("method_name", ["check_in_once", "probe_once"])
def test_supplied_auth_token_skips_login_and_never_writes_token_store(password: str, method_name: str):
    store = _empty_token_store()
    client = _pending_client_for("20260000000")
    if method_name == "check_in_once":
        client.get_transition.side_effect = [
            Transition("record", "form", "未签到"),
            Transition(None, None, "已签到"),
        ]
    login = Mock(side_effect=AssertionError("token_provider must not be called"))
    client_factory = Mock(return_value=client)
    service = CheckinService(
        auth_token="valid-supplied-token",
        token_provider=login,
        client_factory=client_factory,
        token_store=store,
    )

    status = getattr(service, method_name)("20260000000", password)

    expected = CheckinStatus.SUCCESS if method_name == "check_in_once" else CheckinStatus.PROBE_PENDING
    assert status is expected
    client_factory.assert_called_once_with("valid-supplied-token", 10)
    login.assert_not_called()
    store.get.assert_not_called()
    store.save.assert_not_called()
    store.delete.assert_not_called()


def test_supplied_auth_token_identity_mismatch_fails_closed_without_password_fallback():
    store = _empty_token_store()
    client = _pending_client_for("other-student")
    login = Mock(side_effect=AssertionError("mismatch must never fall back to password"))
    sleep = Mock()
    service = CheckinService(
        auth_token="other-student-token",
        token_provider=login,
        client_factory=lambda *_args: client,
        token_store=store,
        sleep=sleep,
    )

    result = service.run_checkin("20260000000", "password", max_attempts=3, retry_delay=2)

    assert result.status == "data_error"
    assert result.attempts == 1
    login.assert_not_called()
    store.get.assert_not_called()
    store.save.assert_not_called()
    store.delete.assert_not_called()
    sleep.assert_not_called()
    client.submit_checkin_form.assert_not_called()


@pytest.mark.parametrize("rejection", [SessionExpiredError(), _http_error(401), _http_error(403)])
def test_expired_supplied_auth_token_with_password_falls_back_once(rejection: Exception):
    store = _empty_token_store()
    stale_client = _pending_client_for("20260000000")
    stale_client.get_student_id.side_effect = rejection
    fresh_client = _pending_client_for("20260000000")
    fresh_client.get_transition.side_effect = [
        Transition("record", "form", "未签到"),
        Transition(None, None, "已签到"),
    ]
    clients = iter([stale_client, fresh_client])
    login = Mock(return_value="fresh-token")
    diagnostic = Mock()
    service = CheckinService(
        auth_token="expired-supplied-token",
        token_provider=login,
        client_factory=lambda *_args: next(clients),
        token_store=store,
        diagnostic=diagnostic,
    )

    assert service.check_in_once("20260000000", "password") is CheckinStatus.SUCCESS
    diagnostic.assert_called_once_with("预置认证令牌已失效，回退至账号密码认证")
    login.assert_called_once_with("20260000000", "password", 10)
    store.save.assert_called_once_with("20260000000", "fresh-token", "20260000000")
    stale_client.submit_checkin_form.assert_not_called()
    fresh_client.submit_checkin_form.assert_called_once_with(form_id="form", payload=ANY)


@pytest.mark.parametrize(
    "failing_method",
    ["get_leave_record_set", "get_transition", "get_dormitory_info"],
)
def test_supplied_token_pre_submit_expiry_recovers_once_in_formal_mode(failing_method: str):
    store = _empty_token_store()
    supplied_client = _pending_client_for("20260000000")
    getattr(supplied_client, failing_method).side_effect = SessionExpiredError("supplied-token-secret")
    fresh_client = _pending_client_for("20260000000")
    fresh_client.get_transition.side_effect = [
        Transition("record", "form", "未签到"),
        Transition(None, None, "已签到"),
    ]
    clients = iter([supplied_client, fresh_client])
    login = Mock(return_value="fresh-token")
    diagnostic = Mock()
    service = CheckinService(
        auth_token="supplied-token",
        token_provider=login,
        client_factory=lambda *_args: next(clients),
        token_store=store,
        diagnostic=diagnostic,
    )

    assert service.check_in_once("20260000000", "password") is CheckinStatus.SUCCESS
    diagnostic.assert_called_once_with("预置认证令牌已失效，回退至账号密码认证")
    login.assert_called_once_with("20260000000", "password", 10)
    store.delete.assert_not_called()
    store.save.assert_called_once_with("20260000000", "fresh-token", "20260000000")
    supplied_client.submit_checkin_form.assert_not_called()
    fresh_client.submit_checkin_form.assert_called_once_with(form_id="form", payload=ANY)


def test_supplied_token_pre_submit_expiry_never_recovers_without_password_or_in_probe():
    store = _empty_token_store()
    supplied_client = _pending_client_for("20260000000")
    supplied_client.get_leave_record_set.side_effect = SessionExpiredError()
    login = Mock(side_effect=AssertionError("must not fall back"))
    service = CheckinService(
        auth_token="supplied-token",
        token_provider=login,
        client_factory=lambda *_args: supplied_client,
        token_store=store,
        diagnostic=Mock(),
    )

    assert service.check_in_once("20260000000", "") is CheckinStatus.DATA_ERROR
    assert service.probe_once("20260000000", "password") is CheckinStatus.DATA_ERROR
    login.assert_not_called()
    store.delete.assert_not_called()
    supplied_client.submit_checkin_form.assert_not_called()


def test_supplied_token_post_submit_expiry_never_double_submits():
    store = _empty_token_store()
    supplied_client = _pending_client_for("20260000000")
    supplied_client.get_transition.side_effect = [Transition("record", "form", "未签到")] + [SessionExpiredError()] * 4
    supplied_client.submit_checkin_form.side_effect = SessionExpiredError()
    login = Mock(side_effect=AssertionError("must never re-auth after submit"))
    service = CheckinService(
        auth_token="supplied-token",
        token_provider=login,
        client_factory=lambda *_args: supplied_client,
        token_store=store,
        sleep=Mock(),
        diagnostic=Mock(),
    )

    assert service.check_in_once("20260000000", "password") is CheckinStatus.DATA_ERROR
    supplied_client.submit_checkin_form.assert_called_once()
    login.assert_not_called()


def test_expired_supplied_auth_token_without_password_fails_closed():
    store = _empty_token_store()
    stale_client = _pending_client_for("20260000000")
    stale_client.get_student_id.side_effect = SessionExpiredError()
    login = Mock(side_effect=AssertionError("must not invoke token_provider without password"))
    sleep = Mock()
    service = CheckinService(
        auth_token="expired-supplied-token",
        token_provider=login,
        client_factory=lambda *_args: stale_client,
        token_store=store,
        sleep=sleep,
        diagnostic=Mock(),
    )

    result = service.run_checkin("20260000000", "", max_attempts=3, retry_delay=2)

    assert result.status == "data_error"
    assert result.attempts == 1
    login.assert_not_called()
    store.save.assert_not_called()
    sleep.assert_not_called()


def test_empty_password_without_tokens_fails_closed_before_token_provider():
    store = _empty_token_store()
    login = Mock(side_effect=AssertionError("must not invoke token_provider with empty password"))
    sleep = Mock()
    service = CheckinService(
        token_provider=login,
        token_store=store,
        sleep=sleep,
        diagnostic=Mock(),
    )

    result = service.run_checkin("20260000000", "", max_attempts=3, retry_delay=2)

    assert result.status == "data_error"
    assert result.attempts == 1
    login.assert_not_called()
    sleep.assert_not_called()


@pytest.mark.parametrize(
    "bad_token",
    [
        "",
        "   ",
        " lead",
        "trail ",
        "bad\ntoken",
        "bad\rtoken",
        "bad\ttoken",
        "bad\x00token",
        "bad\x7ftoken",
        "bad token",
        "中文token",
        "a" * 513,
        12345,
    ],
)
def test_malformed_supplied_auth_token_fails_closed_before_http(bad_token: object):
    store = _empty_token_store()
    login = Mock(side_effect=AssertionError("malformed token must not fall back"))
    client_factory = Mock(side_effect=AssertionError("malformed token must not construct client"))
    sleep = Mock()
    service = CheckinService(
        auth_token=bad_token,  # type: ignore[arg-type]
        token_provider=login,
        client_factory=client_factory,
        token_store=store,
        sleep=sleep,
        diagnostic=Mock(),
    )

    result = service.run_checkin("20260000000", "password", max_attempts=3, retry_delay=2)

    assert result.status == "data_error"
    assert result.attempts == 1
    client_factory.assert_not_called()
    login.assert_not_called()
    store.get.assert_not_called()
    store.save.assert_not_called()
    sleep.assert_not_called()


def test_import_auth_token_validates_and_saves_to_token_store():
    store = _empty_token_store()
    client = _pending_client_for("20260000000")
    login = Mock(side_effect=AssertionError("import must not call token_provider"))
    client_factory = Mock(return_value=client)
    service = CheckinService(
        token_provider=login,
        client_factory=client_factory,
        token_store=store,
    )

    profile = service.import_auth_token("20260000000", "valid-import-token")

    assert profile == StudentProfile("20260000000")
    client_factory.assert_called_once_with("valid-import-token", 10)
    store.save.assert_called_once_with("20260000000", "valid-import-token", "20260000000")
    login.assert_not_called()
    client.submit_checkin_form.assert_not_called()


def test_import_auth_token_rejects_identity_mismatch():
    store = _empty_token_store()
    client = _pending_client_for("other-student")
    service = CheckinService(
        client_factory=lambda *_args: client,
        token_store=store,
    )

    with pytest.raises(AuthError) as caught:
        service.import_auth_token("20260000000", "other-token")

    assert caught.value.reason is AuthFailureReason.TOKEN_EXCHANGE_FAILED
    store.save.assert_not_called()


def test_import_auth_token_rejects_unauthorized_token():
    store = _empty_token_store()
    client = _pending_client_for("20260000000")
    client.get_student_id.side_effect = _http_error(401)
    service = CheckinService(
        client_factory=lambda *_args: client,
        token_store=store,
    )

    with pytest.raises(AuthError) as caught:
        service.import_auth_token("20260000000", "expired-token")

    assert caught.value.reason is AuthFailureReason.TOKEN_EXCHANGE_FAILED
    store.save.assert_not_called()


@pytest.mark.parametrize(
    ("username", "token"),
    [
        ("", "valid-token"),
        ("20260000000", ""),
        ("20260000000", "bad\ntoken"),
        ("20260000000", "a" * 513),
    ],
)
def test_import_auth_token_rejects_invalid_inputs_before_http(username: str, token: str):
    store = _empty_token_store()
    client_factory = Mock(side_effect=AssertionError("must reject before HTTP"))
    service = CheckinService(client_factory=client_factory, token_store=store)

    with pytest.raises(AuthError) as caught:
        service.import_auth_token(username, token)

    assert caught.value.reason is AuthFailureReason.TOKEN_EXCHANGE_FAILED
    client_factory.assert_not_called()
    store.save.assert_not_called()


def test_import_auth_token_propagates_token_store_error():
    store = _empty_token_store()
    store.save.side_effect = TokenStoreError("cache unwritable")
    client = _pending_client_for("20260000000")
    service = CheckinService(
        client_factory=lambda *_args: client,
        token_store=store,
    )

    with pytest.raises(TokenStoreError):
        service.import_auth_token("20260000000", "valid-token")


def test_doctor_supports_supplied_auth_token_without_password_or_cache_mutation():
    store = _empty_token_store()
    client = _pending_client_for("20260000000")
    client.get_transition.return_value = None
    login = Mock(side_effect=AssertionError("doctor must validate supplied token first"))
    service = CheckinService(
        auth_token="doctor-supplied-token",
        token_provider=login,
        client_factory=lambda *_args: client,
        token_store=store,
    )

    report = service.diagnose("20260000000", "")

    assert report.authentication is True
    assert report.leave_policy is True
    assert report.student_profile is True
    assert report.dormitory_schema is True
    assert report.checkin_api is True
    login.assert_not_called()
    store.get.assert_not_called()
    store.save.assert_not_called()
    store.delete.assert_not_called()
    client.submit_checkin_form.assert_not_called()
