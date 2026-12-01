"""Desktop safety tests use fake backends and widgets; never contact school services."""

from __future__ import annotations

import sys
import threading
import types
from unittest.mock import Mock

import pytest

from swu_checkin import desktop
from swu_checkin.desktop_errors import ERROR_MESSAGES, DesktopErrorCode
from swu_checkin.models import CheckinResult
from swu_checkin.status import CheckinStatus


@pytest.fixture
def backend(monkeypatch):
    monkeypatch.setattr(desktop.sys, "platform", "win32")
    instance = Mock()
    instance.self_test.return_value = 0
    instance.run_scheduled.return_value = 0
    module = types.ModuleType("swu_checkin.desktop_backend")
    module.DesktopBackend = Mock(return_value=instance)
    monkeypatch.setitem(sys.modules, "swu_checkin.desktop_backend", module)
    return instance


def test_self_test_does_not_import_tk_or_load_credentials(monkeypatch, backend):
    monkeypatch.setitem(sys.modules, "tkinter", None)
    assert desktop.main(["--self-test"]) == 0
    backend.self_test.assert_called_once_with()
    backend.load_credentials.assert_not_called()
    backend.check_in.assert_not_called()
    backend.run_scheduled.assert_not_called()


def test_scheduled_only_uses_authorized_backend_task(monkeypatch, backend):
    monkeypatch.setitem(sys.modules, "tkinter", None)
    assert desktop.main(["--scheduled"]) == 0
    backend.run_scheduled.assert_called_once_with()
    backend.check_in.assert_not_called()


def test_run_flag_cannot_bypass_confirmation(backend):
    with pytest.raises(SystemExit) as error:
        desktop.main(["--run"])
    assert error.value.code == 2
    backend.check_in.assert_not_called()
    backend.run_scheduled.assert_not_called()


def test_flags_are_mutually_exclusive(backend):
    with pytest.raises(SystemExit):
        desktop.main(["--scheduled", "--self-test"])
    backend.assert_not_called()


def test_default_launch_opens_window_only(monkeypatch, backend):
    tk = types.ModuleType("tkinter")
    root = Mock()
    tk.Tk = Mock(return_value=root)
    monkeypatch.setitem(sys.modules, "tkinter", tk)
    app = Mock()
    monkeypatch.setattr(desktop, "DesktopApp", app)
    assert desktop.main([]) == 0
    app.assert_called_once_with(root, backend)
    root.mainloop.assert_called_once_with()
    backend.check_in.assert_not_called()
    backend.run_scheduled.assert_not_called()
    backend.diagnose.assert_not_called()


def test_headless_failure_does_not_expose_exception(backend, capsys):
    backend.self_test.side_effect = RuntimeError("password=DO_NOT_PRINT")
    assert desktop.main(["--self-test"]) == 1
    captured = capsys.readouterr()
    assert "DO_NOT_PRINT" not in captured.out + captured.err


def test_controller_rejects_overlap_and_calls_callback_on_poll():
    controller = desktop.DesktopController()
    entered, release = threading.Event(), threading.Event()
    callback = Mock()

    def operation():
        entered.set()
        assert release.wait(3)
        return "完成"

    assert controller.start(operation, callback)
    assert entered.wait(3)
    assert controller.busy
    assert not controller.start(Mock(), Mock())
    callback.assert_not_called()
    release.set()
    event = controller.events.get(timeout=3)
    controller.events.put(event)
    assert controller.poll()
    assert not controller.busy
    callback.assert_called_once_with(True, "完成")
    assert not controller.poll()


def test_controller_sanitizes_exception():
    controller = desktop.DesktopController()
    callback = Mock()
    operation = Mock(side_effect=RuntimeError("token=DO_NOT_PRINT"))
    controller.start(operation, callback)
    event = controller.events.get(timeout=3)
    assert "DO_NOT_PRINT" not in repr(event)
    controller.events.put(event)
    controller.poll()
    callback.assert_called_once_with(False, desktop.SAFE_ERROR)


@pytest.fixture
def app():
    app = desktop.DesktopApp.__new__(desktop.DesktopApp)
    app.root = Mock()
    app.backend = Mock()
    app.dialogs = Mock()
    app.controller = desktop.DesktopController()
    app.overview = desktop.OverviewStatus(pending=True)
    app.day = desktop.today_shanghai()
    app.username = Mock()
    app.username.get.return_value = "student"
    app.password = Mock()
    app.password.get.return_value = "private-password"
    app.schedule = Mock()
    app.schedule_mode = Mock()
    app.current_schedule_mode = None
    app.schedule_state_known = True
    app.schedule_status = Mock()
    app.schedule_toggle = Mock()
    app.mode_controls = []
    app.run = Mock()
    app.append = Mock()
    return app


def test_declined_manual_confirmation_never_submits(app):
    app.dialogs.askyesno.return_value = False
    app.check_in()
    app.run.assert_not_called()
    app.backend.check_in.assert_not_called()
    assert desktop.MANUAL_CONFIRMATION in app.dialogs.askyesno.call_args.args[1]
    assert app.dialogs.askyesno.call_args.kwargs["default"] == "no"


def test_accepted_manual_confirmation_submits_once(app):
    app.dialogs.askyesno.return_value = True
    app.check_in()
    app.run.call_args.args[1]()
    app.backend.check_in.assert_called_once_with("student", "private-password", confirmed_day=app.day)
    app.backend.save_credentials.assert_not_called()


def test_probe_never_calls_submit_or_save(app):
    app.probe()
    app.run.call_args.args[1]()
    app.backend.probe.assert_called_once_with("student", "private-password")
    app.backend.check_in.assert_not_called()
    app.backend.save_credentials.assert_not_called()


def test_only_save_button_saves_credentials(app):
    app.save_credentials()
    app.run.call_args.args[1]()
    app.backend.save_credentials.assert_called_once_with("student", "private-password")
    app.backend.check_in.assert_not_called()


def test_blank_credentials_block_action(app):
    app.username.get.return_value = " "
    app.check_in()
    app.run.assert_not_called()
    app.dialogs.askyesno.assert_not_called()


def test_busy_cannot_submit_or_close(app):
    app.controller.busy = True
    app.check_in()
    app.close()
    app.run.assert_not_called()
    app.root.destroy.assert_not_called()
    app.dialogs.showwarning.assert_called_once_with(
        "操作进行中", "请等待当前操作结束后再关闭，以免无法确认操作结果。", parent=app.root
    )


def test_idle_window_closes(app):
    app.close()
    app.root.destroy.assert_called_once_with()


def test_initialization_loads_local_state_only(app):
    app.backend.load_credentials.return_value = ("stored-user", "stored-password")
    app.backend.schedule_mode.return_value = None
    app._restore_local_state()
    value = app.run.call_args.args[1]()
    app.run.call_args.args[2](True, value)
    app.username.set.assert_called_once_with("stored-user")
    app.schedule.set.assert_called_with(False)
    app.backend.check_in.assert_not_called()
    app.backend.probe.assert_not_called()
    app.backend.diagnose.assert_not_called()
    app.backend.save_credentials.assert_not_called()
    app.backend.set_schedule.assert_not_called()


def test_automatic_schedule_requires_confirmation(app):
    app.schedule.get.return_value = True
    app.schedule_mode.get.return_value = "checkin"
    app.dialogs.askyesno.return_value = False
    app.change_schedule()
    app.run.assert_not_called()
    app.backend.set_schedule.assert_not_called()
    app.schedule.set.assert_called_with(False)


def test_automatic_schedule_explicit_consent(app):
    app.schedule.get.return_value = True
    app.schedule_mode.get.return_value = "checkin"
    app.dialogs.askyesno.return_value = True
    app.backend.schedule_mode.return_value = "checkin"
    app.change_schedule()
    assert "自动签到" in app.run.call_args.args[1]()
    app.backend.set_schedule.assert_called_once_with(True, mode="checkin")


def test_readonly_schedule_is_explicit_but_never_submits(app):
    app.schedule.get.return_value = True
    app.schedule_mode.get.return_value = "probe"
    app.backend.schedule_mode.return_value = "probe"
    app.change_schedule()
    app.run.call_args.args[1]()
    app.backend.set_schedule.assert_called_once_with(True, mode="probe")
    app.backend.check_in.assert_not_called()


def test_schedule_disable_does_not_require_submission_consent(app):
    app.schedule.get.return_value = False
    app.schedule_mode.get.return_value = "checkin"
    app.backend.schedule_mode.return_value = None
    app.change_schedule()
    app.run.call_args.args[1]()
    app.backend.set_schedule.assert_called_once_with(False, mode="checkin")
    app.dialogs.askyesno.assert_not_called()


def test_safe_result_rendering():
    result = CheckinResult.from_status(CheckinStatus.PROBE_PENDING, attempts=1, duration_ms=5, mode="probe")
    assert desktop.describe_result(result) == "只读检测结果：检测到待签到任务（未提交）（尝试 1 次，用时 5 毫秒）"


def test_controller_exposes_only_reviewed_errors():
    controller = desktop.DesktopController()
    callback = Mock()
    controller.start(Mock(side_effect=desktop.DesktopError(DesktopErrorCode.LEGACY_TASK_EXISTS)), callback)
    event = controller.events.get(timeout=3)
    controller.events.put(event)
    controller.poll()
    callback.assert_called_once_with(False, DesktopErrorCode.LEGACY_TASK_EXISTS)
    assert desktop.describe_result(callback.call_args.args[1]) == ERROR_MESSAGES[DesktopErrorCode.LEGACY_TASK_EXISTS]


def test_manual_result_warns_if_local_record_failed(app):
    app.dialogs.askyesno.return_value = True
    app.backend.last_warning = "签到结果已返回，但本地状态未能保存。"
    app.check_in()
    app.run.call_args.args[2](True, None)
    app.append.assert_called_once_with(app.backend.last_warning)


def test_startup_local_reads_use_worker(app):
    app._restore_local_state()
    app.backend.load_credentials.assert_not_called()
    app.backend.schedule_mode.assert_not_called()
    app.run.assert_called_once()


def test_active_schedule_mode_cannot_look_like_another_mode(app):
    app.current_schedule_mode = "checkin"
    control = Mock()
    app.mode_controls = [control]
    app._sync_schedule()
    app.schedule_mode.set.assert_called_once_with("checkin")
    control.configure.assert_called_once_with(state="disabled")


@pytest.mark.parametrize(
    "secret",
    ["server response raw", "https://host.invalid/?token=secret", "password-secret", r"C:\Users\private\token"],
)
def test_desktop_error_rejects_external_text(secret):
    with pytest.raises(TypeError, match="DesktopError requires a DesktopErrorCode") as caught:
        desktop.DesktopError(secret)
    assert secret not in str(caught.value)


@pytest.mark.parametrize("typed", [False, True])
def test_controller_never_renders_exception_text(typed):
    secret = "server-body https://host.invalid/?token=secret password-secret"
    error = desktop.DesktopError(DesktopErrorCode.CONFIG_INVALID) if typed else RuntimeError(secret)
    error.args = (secret,)
    controller = desktop.DesktopController()
    callback = Mock()
    controller.start(Mock(side_effect=error), callback)
    event = controller.events.get(timeout=3)
    controller.events.put(event)
    controller.poll()
    expected = DesktopErrorCode.CONFIG_INVALID if typed else desktop.SAFE_ERROR
    callback.assert_called_once_with(False, expected)
    assert secret not in desktop.describe_result(callback.call_args.args[1])


@pytest.mark.parametrize("typed", [False, True])
def test_startup_dialog_uses_fixed_error_only(monkeypatch, backend, typed):
    secret = "raw response https://host.invalid/?token=secret password-secret"
    error = desktop.DesktopError(DesktopErrorCode.WINDOWS_REQUIRED) if typed else RuntimeError(secret)
    error.args = (secret,)
    monkeypatch.setattr(sys.modules["swu_checkin.desktop_backend"].DesktopBackend, "side_effect", error)
    tk = types.ModuleType("tkinter")
    tk.messagebox = Mock()
    monkeypatch.setitem(sys.modules, "tkinter", tk)
    assert desktop.main([]) == 1
    expected = ERROR_MESSAGES[DesktopErrorCode.WINDOWS_REQUIRED] if typed else desktop.SAFE_ERROR
    tk.messagebox.showerror.assert_called_once_with("无法启动签到助手", expected)


def test_error_message_vocabulary_is_complete_and_immutable():
    assert set(ERROR_MESSAGES) == set(DesktopErrorCode)
    with pytest.raises(TypeError):
        ERROR_MESSAGES[DesktopErrorCode.WINDOWS_REQUIRED] = "external"


def test_unknown_schedule_restore_never_displays_disabled(app):
    app._restore_local_state()
    restored = app.run.call_args.args[2]
    restored(False, "无法确认计划任务状态")
    assert app.schedule_state_known is False
    app.schedule_status.set.assert_called_with("计划任务状态未知：无法确认计划任务状态")
    app.schedule_toggle.configure.assert_called_with(state="disabled")
    app.schedule.set.assert_not_called()


def test_unknown_schedule_state_cannot_enable_or_disable(app):
    app.schedule_state_known = False
    app.change_schedule()
    app.backend.set_schedule.assert_not_called()
    app.run.assert_not_called()
    app.schedule_status.set.assert_called_with("计划任务状态未知：无法确认计划任务状态")


def test_schedule_change_query_failure_marks_unknown(app):
    app.schedule.get.return_value = False
    app.change_schedule()
    changed = app.run.call_args.args[2]
    changed(False, DesktopErrorCode.TASK_QUERY_FAILED)
    assert app.schedule_state_known is False
    app.schedule_status.set.assert_called_with("计划任务状态未知：无法确认计划任务状态")


@pytest.mark.parametrize(
    "code",
    [
        DesktopErrorCode.DIAGNOSIS_FAILED,
        DesktopErrorCode.SAVED_CREDENTIALS_REQUIRED,
        DesktopErrorCode.LEGACY_TASK_EXISTS,
        DesktopErrorCode.MODE_REQUIRED,
        DesktopErrorCode.FROZEN_REQUIRED,
    ],
)
@pytest.mark.parametrize("previous_mode", [None, "probe", "checkin"])
def test_known_schedule_failure_preserves_confirmed_state(app, code, previous_mode):
    app.current_schedule_mode = previous_mode
    app.schedule.get.return_value = False
    app.change_schedule()
    changed = app.run.call_args.args[2]
    changed(False, code)
    assert app.schedule_state_known is True
    assert app.current_schedule_mode == previous_mode
    app.schedule_toggle.configure.assert_called_with(state="normal")
    assert desktop.describe_result(code) == ERROR_MESSAGES[code]


def test_generic_schedule_failure_keeps_previous_state_and_redacts(app):
    app.current_schedule_mode = "probe"
    app.schedule.get.return_value = False
    app.change_schedule()
    change, changed = app.run.call_args.args[1:]
    app.backend.set_schedule.side_effect = RuntimeError("token-secret https://private.invalid/?password=secret")
    callback = Mock(side_effect=changed)
    app.controller.start(change, callback)
    event = app.controller.events.get(timeout=3)
    app.controller.events.put(event)
    app.controller.poll()
    callback.assert_called_once_with(False, desktop.SAFE_ERROR)
    assert app.schedule_state_known is True
    assert app.current_schedule_mode == "probe"


@pytest.mark.parametrize("code", list(DesktopErrorCode))
def test_reviewed_error_messages_render_unchanged(code):
    assert desktop.describe_result(code) == ERROR_MESSAGES[code]


def test_controller_rejects_tampered_error_code():
    error = desktop.DesktopError(DesktopErrorCode.CONFIG_INVALID)
    error.code = "token-secret server-response"
    controller = desktop.DesktopController()
    callback = Mock()
    controller.start(Mock(side_effect=error), callback)
    event = controller.events.get(timeout=3)
    controller.events.put(event)
    controller.poll()
    callback.assert_called_once_with(False, desktop.SAFE_ERROR)


@pytest.mark.parametrize("code", [DesktopErrorCode.TASK_QUERY_FAILED, DesktopErrorCode.TASK_STATE_UNCERTAIN])
def test_uncertain_schedule_completion_disables_without_claiming_state(app, code):
    app.current_schedule_mode = "probe"
    app.mode_controls = [Mock()]
    app.schedule.get.return_value = False
    app.change_schedule()
    changed = app.run.call_args.args[2]
    changed(False, code)
    assert app.schedule_state_known is False
    app.schedule_toggle.configure.assert_called_with(state="disabled")
    app.mode_controls[0].configure.assert_called_with(state="disabled")
    app.schedule.set.assert_not_called()
    app.schedule_status.set.assert_called_with("计划任务状态未知：无法确认计划任务状态")


@pytest.mark.parametrize(
    "failure", [RuntimeError("token-secret"), desktop.DesktopError(DesktopErrorCode.CONFIG_INVALID)]
)
def test_post_backend_mutation_gui_verification_failure_is_uncertain(app, failure):
    app.schedule.get.return_value = False
    app.backend.schedule_mode.side_effect = failure
    app.change_schedule()
    with pytest.raises(desktop.DesktopError) as caught:
        app.run.call_args.args[1]()
    assert caught.value.code is DesktopErrorCode.TASK_STATE_UNCERTAIN
    assert "secret" not in desktop.describe_result(caught.value.code)


@pytest.mark.parametrize("fails", [False, True])
def test_busy_close_then_operation_completion_allows_close(app, fails):
    entered, release = threading.Event(), threading.Event()

    def operation():
        entered.set()
        assert release.wait(3)
        if fails:
            raise RuntimeError("server-response token-secret password-secret")
        return "完成"

    callback = Mock()
    assert app.controller.start(operation, callback)
    try:
        assert entered.wait(3)
        app.close()
        app.root.destroy.assert_not_called()
        app.dialogs.showwarning.assert_called_once_with(
            "操作进行中", "请等待当前操作结束后再关闭，以免无法确认操作结果。", parent=app.root
        )
    finally:
        release.set()
    event = app.controller.events.get(timeout=3)
    app.controller.events.put(event)
    assert app.controller.poll()
    assert app.controller.busy is False
    callback.assert_called_once_with(not fails, desktop.SAFE_ERROR if fails else "完成")
    app.close()
    app.root.destroy.assert_called_once_with()
    assert app.dialogs.showwarning.call_count == 1


@pytest.mark.parametrize(
    ("status", "mode", "title", "pending"),
    (
        (CheckinStatus.NO_TASK, "probe", "当前无待办", False),
        (CheckinStatus.PROBE_PENDING, "probe", "待签到", True),
        (CheckinStatus.ALREADY_CHECKED_IN, "probe", "已签到", False),
        (CheckinStatus.SUCCESS, "checkin", "已签到", False),
        (CheckinStatus.ON_LEAVE, "probe", "请假中", False),
        (CheckinStatus.LOGIN_FAILED, "probe", "登录失败", False),
        (CheckinStatus.DATA_ERROR, "probe", "查询失败", False),
        (CheckinStatus.DATA_ERROR, "checkin", "提交结果未确认", False),
    ),
)
def test_overview_reflects_backend_evidence(status, mode, title, pending):
    result = CheckinResult.from_status(status, attempts=1, duration_ms=20, mode=mode)
    state = desktop.overview_result(mode, result)
    assert (state.title, state.detail, state.pending) == (title, result.message, pending)


@pytest.fixture
def live_app():
    tk = pytest.importorskip("tkinter")
    try:
        root = tk.Tk()
    except tk.TclError:
        pytest.skip("Tk display unavailable")
    root.withdraw()
    backend = Mock()
    backend.load_credentials.return_value = ("student", "synthetic")
    backend.schedule_mode.return_value = None
    backend.last_warning = ""
    app = desktop.DesktopApp(root, backend, dark=True)
    try:
        settle_worker(app)
        yield app
    finally:
        root.destroy()


def settle_worker(app):
    event = app.controller.events.get(timeout=3)
    app.controller.events.put(event)
    app.controller.poll()


def test_live_navigation_query_retry_and_cancel(live_app):
    app = live_app
    assert app.overview.title == "尚未查询"
    assert app.view.primary["text"] == "查询签到状态"
    app.backend.check_in.assert_not_called()
    app.backend.probe.assert_not_called()

    app.backend.probe.side_effect = (
        RuntimeError("server-payload-private"),
        CheckinResult.from_status(CheckinStatus.PROBE_PENDING, attempts=1, duration_ms=1, mode="probe"),
    )
    app.probe()
    app.show_page("account")
    app.show_page("settings")
    app.probe()
    app.show_page("home")
    assert app.controller.busy
    settle_worker(app)
    assert app.overview.title == "查询失败"
    assert "server-payload-private" not in app.view.last_detail.get()
    app.probe()
    settle_worker(app)
    assert app.backend.probe.call_count == 2
    assert app.view.primary["text"] == "手动签到…"

    app.dialogs = Mock()
    app.dialogs.askyesno.return_value = False
    app.view.primary.invoke()
    app.backend.check_in.assert_not_called()
    app.diagnose()
    settle_worker(app)
    assert app.overview.pending
    app.password.set("synthetic")
    app.username.set("student")
    assert app.overview.pending
    app.password.set("different-password")
    assert not app.overview.pending
    app.check_in()
    app.username.set("another-student")
    assert app.overview.title == "尚未查询"
    assert app.view.last_time.get() == "暂无查询记录"
    app.backend.check_in.assert_not_called()


def test_midnight_invalidates_pending_result_and_inflight_query(live_app, monkeypatch):
    app = live_app
    app.backend.probe.return_value = CheckinResult.from_status(
        CheckinStatus.PROBE_PENDING, attempts=1, duration_ms=1, mode="probe"
    )
    app.probe()
    event = app.controller.events.get(timeout=3)
    app.controller.events.put(event)
    monkeypatch.setattr(desktop, "today_shanghai", lambda: "2099-01-02")
    app.root.after_cancel(app._poll_id)
    app._poll()
    assert app.overview.title == "尚未查询"
    assert app.view.last_time.get() == "暂无查询记录"


def test_keyboard_return_after_escape_stays_on_visible_page(live_app):
    app = live_app
    app.root.deiconify()
    app.show_page("account")
    app.root.update()
    entry = next(w for w in app.controls if w.winfo_class() == "TEntry")
    entry.focus_force()
    app.root.update()
    entry.event_generate("<Escape>")
    app.root.update()
    assert app.view.page == "home"
    assert app.root.focus_get() is app.view.nav_buttons["home"]
    app.root.focus_get().event_generate("<Return>")
    app.root.update()
    app.backend.save_credentials.assert_not_called()
    app.backend.check_in.assert_not_called()


def test_confirmation_cannot_submit_an_expired_task(app, monkeypatch):
    day = app.day
    clock = iter((day, "2099-01-03"))
    monkeypatch.setattr(desktop, "today_shanghai", lambda: next(clock))
    app.dialogs.askyesno.return_value = True
    app.check_in()
    app.run.assert_not_called()


@pytest.mark.parametrize("failed", ["credentials", "schedule"])
def test_failed_local_read_preserves_the_independent_result(live_app, failed):
    app = live_app
    app.username.set("")
    app.password.set("")
    app.backend.load_credentials.return_value = ("restored", "saved-secret")
    app.backend.schedule_mode.return_value = "checkin"
    if failed == "credentials":
        app.backend.load_credentials.side_effect = desktop.DesktopError(DesktopErrorCode.CREDENTIAL_LOAD_FAILED)
    else:
        app.backend.schedule_mode.side_effect = RuntimeError("server-secret")
    app._restore_local_state()
    settle_worker(app)
    if failed == "credentials":
        assert app.schedule_state_known and app.schedule.get()
        assert app.current_schedule_mode == "checkin"
        assert app.username.get() == ""
    else:
        assert app.username.get() == "restored"
        assert not app.schedule_state_known and app.schedule_toggle.instate(["disabled"])
        app.backend.schedule_mode.side_effect = None
        app.backend.status_text.return_value = "尚无本地正式签到记录"
        app.local_status()
        settle_worker(app)
        assert app.schedule_state_known and app.current_schedule_mode == "checkin"
    log = app.output.get("1.0", "end")
    assert "saved-secret" not in log and "server-secret" not in log
    app.backend.check_in.assert_not_called()
    app.backend.set_schedule.assert_not_called()


def test_switching_accounts_clears_current_feedback_and_rejects_old_completion(live_app):
    app = live_app
    app.backend.probe.return_value = CheckinResult.from_status(
        CheckinStatus.PROBE_PENDING, attempts=1, duration_ms=1, mode="probe"
    )
    app.probe()
    settle_worker(app)
    assert "待签到" in app.progress.get()
    app.username.set("different-user")
    assert not app.progress.get()
    app.probe()
    app.username.set("third-user")
    settle_worker(app)
    assert not app.overview.pending
    assert app.view.last_time.get() == "暂无查询记录"
    assert "待签到" not in app.progress.get()


def test_schedule_toggle_stays_disabled_if_refreshed_while_busy(live_app):
    app = live_app
    app.backend.diagnose.return_value = True
    app.diagnose()
    app.change_schedule()
    assert app.schedule_toggle.instate(["disabled"])
    assert all(control.instate(["disabled"]) for control in app.mode_controls)
    settle_worker(app)
    assert not app.schedule_toggle.instate(["disabled"])
    app.backend.set_schedule.assert_not_called()


def test_keychain_read_reports_result_even_for_same_account(live_app):
    app = live_app
    app.presentation = desktop.MACOS_PRESENTATION
    app.load_credentials()
    settle_worker(app)
    assert app.progress.get() == "已读取钥匙串账号（未联网）。"
    app.backend.load_credentials.return_value = None
    app.load_credentials()
    settle_worker(app)
    assert app.progress.get() == "钥匙串中尚无已存账号。"
    assert "synthetic" not in app.output.get("1.0", "end")


@pytest.mark.parametrize("cross_midnight", [False, True])
def test_confirmed_desktop_day_is_checked_at_business_submit(app, tmp_path, monkeypatch, cross_midnight):
    from swu_checkin import desktop_operations, service
    from swu_checkin.api_models import CheckinSubmission, DormitoryInfo, PendingTransition, StudentProfile

    day = {"value": "2026-12-01"}
    for module in (desktop, desktop_operations, service):
        monkeypatch.setattr(module, "today_shanghai", lambda: day["value"], raising=False)
    monkeypatch.delenv("SWUDK_PROBE_ONLY", raising=False)
    app.day = day["value"]
    app.backend = desktop_operations.DesktopOperations(tmp_path)
    app.dialogs.askyesno.return_value = True
    client = Mock()
    client.submit_checkin_form.return_value = {"code": 0, "success": True}
    submission = CheckinSubmission(
        StudentProfile("student"), DormitoryInfo(29.0, 106.0, "test", "01"), PendingTransition("id", "form")
    )

    def retry_sleep(_delay):
        if cross_midnight:
            day["value"] = "2026-12-02"

    monkeypatch.setattr(app.backend, "_options", lambda: {"sleep": retry_sleep, "diagnostic": lambda _: None})
    monkeypatch.setattr(desktop_operations.formal_execution, "execute_formal_checkin_with_lock", lambda fn: fn())
    monkeypatch.setattr(
        service.CheckinService,
        "_prepare_pre_submit",
        Mock(side_effect=[(CheckinStatus.NO_TASK, client, None), (None, client, submission)]),
    )
    app.check_in()
    perform = app.run.call_args.args[1]
    if cross_midnight:
        with pytest.raises(desktop.DesktopError) as stopped:
            perform()
        assert stopped.value.code is DesktopErrorCode.CONFIRMATION_EXPIRED
        client.submit_checkin_form.assert_not_called()
        assert not (tmp_path / "status.json").exists()
    else:
        assert perform().code == CheckinStatus.SUCCESS
        client.submit_checkin_form.assert_called_once()


@pytest.mark.parametrize(
    ("username", "password", "summary"),
    [("student", "", "待补全"), ("", "test-secret", "待补全"), ("", "", "尚未填写")],
)
def test_partial_credentials_do_not_report_a_ready_account(live_app, username, password, summary):
    app = live_app
    app.username.set(username)
    app.password.set(password)
    assert app.view.account_summary.get() == summary
    assert app.view.primary["text"] == "填写校园账号"
