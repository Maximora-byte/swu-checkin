"""Chinese desktop entry point; launching never submits a check-in."""

from __future__ import annotations

import argparse
import queue
import sys
import threading
from collections.abc import Callable, Sequence
from dataclasses import dataclass
from typing import Any

from . import __version__
from .desktop_errors import ERROR_MESSAGES, DesktopError, DesktopErrorCode
from .models import CheckinResult
from .time_utils import now_shanghai, today_shanghai

LOCATION_WARNING = "本工具不测量真实 GPS；提交使用学校记录的固定寝室坐标，不代表您当前的位置。"
MANUAL_CONFIRMATION = "本人当前在寝且符合学校规则，了解本工具不测量真实GPS"
SCHEDULE_CONFIRMATION = (
    "启用后，计划任务会使用已保存账号自动提交签到，不会每次询问。\n"
    "仅在您能确保每次运行时本人在寝且符合学校规则的情况下启用；不满足时须提前关闭。\n\n"
    + LOCATION_WARNING
    + "\n\n确认授权自动签到？"
)
SAFE_ERROR = "操作未完成。请检查网络、账号、系统权限或本地配置后重试；未显示敏感诊断信息。"


@dataclass(frozen=True)
class DesktopPresentation:
    native_quit_command: str | None = None
    scheduling: bool = True
    explicit_credentials: bool = False
    font_family: str = "Microsoft YaHei UI"
    credential_notice: str = "只有点击“保存账号”才会保存；使用 Windows 当前用户加密保护。"
    saved_notice: str = "账号已由 Windows 当前用户加密保存；尚未验证登录。"


MACOS_PRESENTATION = DesktopPresentation(
    native_quit_command="::tk::mac::Quit",
    scheduling=False,
    explicit_credentials=True,
    font_family="PingFang SC",
    credential_notice="账号默认仅在内存中；只有点击“保存账号”才存入 macOS 钥匙串。令牌仅保存在本次窗口内存。",
    saved_notice="账号已保存到 macOS 钥匙串；尚未验证登录。",
)


def _safe_operation(operation: Callable[[], Any]) -> tuple[bool, Any]:
    try:
        return True, operation()
    except DesktopError as error:
        return False, error.code if isinstance(error.code, DesktopErrorCode) else SAFE_ERROR
    except Exception:
        # Exception strings may contain passwords, URLs, tokens, or server payloads.
        return False, SAFE_ERROR


class DesktopController:
    """Run one backend operation at a time, delivering results on the UI thread."""

    def __init__(self) -> None:
        self.busy = False
        self.events: queue.Queue[tuple[bool, Any]] = queue.Queue()
        self.callback: Callable[[bool, Any], None] | None = None

    def start(self, operation: Callable[[], Any], callback: Callable[[bool, Any], None]) -> bool:
        if self.busy:
            return False
        self.busy = True
        self.callback = callback

        def work() -> None:
            self.events.put(_safe_operation(operation))

        threading.Thread(target=work, name="desktop-operation", daemon=True).start()
        return True

    def poll(self) -> bool:
        try:
            success, value = self.events.get_nowait()
        except queue.Empty:
            return False
        self.busy = False
        callback, self.callback = self.callback, None
        if callback is not None:
            callback(success, value)
        return True


def describe_result(value: object) -> str:
    if isinstance(value, DesktopErrorCode):
        return ERROR_MESSAGES[value]
    if isinstance(value, CheckinResult):
        operation = "只读检测" if value.mode == "probe" else "签到"
        return f"{operation}结果：{value.message}（尝试 {value.attempts} 次，用时 {value.duration_ms} 毫秒）"
    if isinstance(value, str):
        return value
    return "操作完成"


@dataclass(frozen=True)
class OverviewStatus:
    title: str = "尚未查询"
    detail: str = "查询学校服务，查看今天是否有待签到任务。"
    tone: str = "primary"
    pending: bool = False


def overview_result(mode: str, value: object) -> OverviewStatus:
    if not isinstance(value, CheckinResult):
        return OverviewStatus("查询失败" if mode == "probe" else "提交结果未确认", describe_result(value), "error")
    names = {
        "no_task": ("当前无待办", "primary"),
        "success": ("已签到", "success"),
        "already_checked_in": ("已签到", "success"),
        "on_leave": ("请假中", "primary"),
        "probe_pending": ("待签到", "caution_text"),
        "login_failed": ("登录失败", "error"),
        "data_error": ("查询失败" if mode == "probe" else "提交结果未确认", "error"),
    }
    title, tone = names[value.status]
    return OverviewStatus(title, value.message, tone, value.status == "probe_pending")


class DesktopApp:
    presentation = DesktopPresentation()
    output: Any
    schedule_toggle: Any
    mode_controls: list[Any]

    def __init__(
        self,
        root: Any,
        backend: Any,
        presentation: DesktopPresentation | None = None,
        *,
        dark: bool | None = None,
    ) -> None:
        import tkinter as tk
        from tkinter import messagebox

        from .desktop_ui import DesktopView

        self.presentation = presentation or self.presentation
        self.root = root
        self.backend = backend
        self.dialogs = messagebox
        self.controller = DesktopController()
        self.controls: list[Any] = []
        self.username = tk.StringVar(master=root)
        self.password = tk.StringVar(master=root)
        self.progress = tk.StringVar(master=root)
        self.schedule = tk.BooleanVar(master=root)
        self.schedule_mode = tk.StringVar(master=root, value="probe")
        self.schedule_status = tk.StringVar(master=root, value="正在读取本地状态")
        self.mode_controls = []
        self.overview = OverviewStatus()
        self.day = today_shanghai()
        self.schedule_state_known = False
        self.current_schedule_mode: str | None = None
        root.title(f"SWU 查寝 {__version__} · MatchAll")
        root.geometry("1040x680")
        root.minsize(400, 380)
        self._register_close_handlers()
        self.view = DesktopView(self, dark=dark)
        self._input_revision = 0
        self._last_inputs = ("", "")
        self.username.trace_add("write", self._credentials_changed)
        self.password.trace_add("write", self._credentials_changed)
        self._restore_local_state()
        self._poll_id = root.after(100, self._poll)
        root.bind("<Destroy>", self._cancel_poll, add="+")

    def _cancel_poll(self, event: Any) -> None:
        if event.widget is self.root:
            self.root.after_cancel(self._poll_id)

    def _credentials_changed(self, *_: str) -> None:
        inputs = (self.username.get().strip(), self.password.get())
        if inputs != self._last_inputs:
            self._last_inputs = inputs
            self._input_revision += 1
            self.progress.set("")
            self._reset_overview()

    def show_page(self, page: str) -> None:
        self.view.show_page(page)

    def _reset_overview(self) -> None:
        self.overview = OverviewStatus()
        self.view.last_time.set("暂无查询记录")
        self.view.last_detail.set("查询或签到完成后在此显示。")
        self.view.refresh()

    def _register_close_handlers(self) -> None:
        self.root.protocol("WM_DELETE_WINDOW", self.close)
        if self.presentation.native_quit_command:
            # macOS menu/Dock Quit otherwise exits without WM_DELETE_WINDOW.
            self.root.createcommand(self.presentation.native_quit_command, self.close)

    def _restore_local_state(self) -> None:
        if self.presentation.explicit_credentials:
            self.append("未读取钥匙串；如需使用已存账号，请点击“读取已存账号”。")
            return

        def load() -> tuple[tuple[bool, Any], tuple[bool, Any]]:
            return _safe_operation(self.backend.load_credentials), _safe_operation(self.backend.schedule_mode)

        def restored(success: bool, value: Any) -> str | None:
            if not success:
                self.schedule_state_known = False
                self._sync_schedule()
                return None
            (account_ok, credentials), schedule = value
            if account_ok and credentials:
                self.username.set(credentials[0])
                self.password.set(credentials[1])
            notices = [] if account_ok else [describe_result(credentials)]
            schedule_error = self._apply_schedule_read(schedule)
            if schedule_error:
                notices.append(schedule_error)
            return "；".join(notices) if notices else "已读取本地配置；尚未连接学校服务。"

        self.run("读取本地配置（不联网）", load, restored)

    def _apply_schedule_read(self, outcome: tuple[bool, Any]) -> str:
        self.schedule_state_known, mode_or_error = outcome
        if self.schedule_state_known:
            self.current_schedule_mode = mode_or_error
        self._sync_schedule()
        return "" if self.schedule_state_known else describe_result(mode_or_error)

    def _sync_schedule(self) -> None:
        if not self.presentation.scheduling:
            return
        if not self.schedule_state_known:
            self.schedule_status.set("计划任务状态未知：无法确认计划任务状态")
            self.schedule_toggle.configure(state="disabled")
            self.schedule_toggle.state(["alternate", "!selected"])
            for control in self.mode_controls:
                control.configure(state="disabled")
            return
        self.schedule_status.set("计划任务已启用" if self.current_schedule_mode else "计划任务已关闭")
        self.schedule_toggle.state(["!alternate"])
        self.schedule_toggle.configure(state="disabled" if self.controller.busy else "normal")
        self.schedule.set(self.current_schedule_mode is not None)
        if self.current_schedule_mode:
            self.schedule_mode.set(self.current_schedule_mode)
        for control in self.mode_controls:
            control.configure(state="disabled" if self.controller.busy or self.current_schedule_mode else "normal")

    def append(self, message: str) -> None:
        self.output.configure(state="normal")
        self.output.insert("end", message + "\n")
        self.output.see("end")
        self.output.configure(state="disabled")

    def _credentials(self) -> tuple[str, str] | None:
        username, password = self.username.get().strip(), self.password.get()
        if not username or not password:
            self.dialogs.showwarning("请填写账号", "请输入账号和密码。", parent=self.root)
            return None
        return username, password

    def run(
        self,
        label: str,
        operation: Callable[[], Any],
        finish: Callable[[bool, Any], str | None] | None = None,
        *,
        checkin_mode: str | None = None,
    ) -> None:
        operation_day = self.day
        input_revision = self._input_revision

        def completed(success: bool, value: Any) -> None:
            for control in self.controls:
                control.configure(state="normal")
            stale_checkin = checkin_mode and (self.day != operation_day or input_revision != self._input_revision)
            if checkin_mode and not stale_checkin:
                self.overview = overview_result(checkin_mode, value)
                action = "只读查询" if checkin_mode == "probe" else "手动签到"
                self.view.last_time.set(f"{now_shanghai():%H:%M}  ·  {action}")
                if isinstance(value, CheckinResult):
                    self.view.last_detail.set(f"尝试次数   {value.attempts} 次\n响应耗时   {value.duration_ms} 毫秒")
                else:
                    self.view.last_detail.set(describe_result(value))
            if not isinstance(value, tuple):
                message = describe_result(value)
                if stale_checkin:
                    self.progress.set("")
                    self.append(f"此前操作记录：{message}")
                else:
                    self.progress.set(message)
                    self.append(message)
            if finish:
                feedback = finish(success, value)
                if feedback is not None:
                    self.progress.set(feedback)
                    self.append(feedback)
            self._sync_schedule()
            self.view.refresh()

        if self.controller.start(operation, completed):
            for control in self.controls:
                control.configure(state="disabled")
            if checkin_mode:
                self.overview = OverviewStatus("正在查询" if checkin_mode == "probe" else "正在提交", label + "…")
            self.view.refresh()
            self.progress.set(label + "，请稍候…")
            self.append(label + "…")

    def _poll(self) -> None:
        today = today_shanghai()
        if today != self.day:
            self.day = today
            self._reset_overview()
        self.controller.poll()
        self._poll_id = self.root.after(100, self._poll)

    def save_credentials(self) -> None:
        if self.controller.busy or not (credentials := self._credentials()):
            return

        def save() -> str:
            self.backend.save_credentials(*credentials)
            return self.presentation.saved_notice

        self.run("保存账号", save)

    def load_credentials(self) -> None:
        if self.controller.busy or not self.presentation.explicit_credentials:
            return

        def loaded(success: bool, value: Any) -> str | None:
            if success:
                if value is not None:
                    self.username.set(value[0])
                    self.password.set(value[1])
                return "已读取钥匙串账号（未联网）。" if value is not None else "钥匙串中尚无已存账号。"
            return None

        self.run("读取钥匙串账号（不联网）", self.backend.load_credentials, loaded)

    def delete_credentials(self) -> None:
        if self.controller.busy or not self.presentation.explicit_credentials:
            return
        if not self.dialogs.askyesno(
            "清除已存账号",
            "从 macOS 钥匙串清除此应用保存的账号，并清空当前窗口账号与内存令牌？",
            parent=self.root,
            default="no",
        ):
            return

        def removed(success: bool, _value: Any) -> str | None:
            if success:
                self.username.set("")
                self.password.set("")
                return "已清除本应用的已存账号、当前输入与内存令牌。"
            return None

        self.run("清除已存账号", self.backend.delete_credentials, removed)

    def diagnose(self) -> None:
        if self.controller.busy or not (credentials := self._credentials()):
            return
        self.run(
            "检测登录（只读）",
            lambda: (
                "登录检测通过（未提交签到）"
                if self.backend.diagnose(*credentials)
                else "登录检测未通过，请检查账号、密码和网络。"
            ),
        )

    def probe(self) -> None:
        if self.controller.busy or not (credentials := self._credentials()):
            return
        self.run("检测签到状态（只读）", lambda: self.backend.probe(*credentials), checkin_mode="probe")

    def check_in(self) -> None:
        confirmed_day = self.day
        if self.controller.busy or not self.overview.pending or confirmed_day != today_shanghai():
            return
        if not (credentials := self._credentials()):
            return
        if not self.dialogs.askyesno(
            "确认手动签到",
            LOCATION_WARNING + "\n\n" + MANUAL_CONFIRMATION + "\n\n是否确认并提交签到？",
            parent=self.root,
            default="no",
        ):
            return

        # Native confirmation dialogs run a nested event loop and can cross midnight.
        if confirmed_day != today_shanghai() or not self.overview.pending:
            return

        def finished(success: bool, _value: Any) -> None:
            if success and isinstance(self.backend.last_warning, str) and self.backend.last_warning:
                self.append(self.backend.last_warning)

        self.run(
            "提交签到，请勿关闭窗口",
            lambda: self.backend.check_in(*credentials, confirmed_day=confirmed_day),
            finished,
            checkin_mode="checkin",
        )

    def local_status(self) -> None:
        if not self.presentation.scheduling:
            self.run("读取本地状态", self.backend.status_text)
            return

        def load() -> tuple[tuple[bool, Any], tuple[bool, Any]]:
            return _safe_operation(self.backend.status_text), _safe_operation(self.backend.schedule_mode)

        def refreshed(success: bool, value: Any) -> str | None:
            if success:
                (_, status_text), schedule = value
                schedule_error = self._apply_schedule_read(schedule)
                message = describe_result(status_text)
                if schedule_error:
                    message += "\n" + schedule_error
                return message
            return None

        self.run("读取本地状态", load, refreshed)

    def change_schedule(self) -> None:
        if not self.presentation.scheduling:
            return
        if self.controller.busy or not self.schedule_state_known:
            self._sync_schedule()
            return
        enabled, mode = self.schedule.get(), self.schedule_mode.get()
        if (
            enabled
            and mode == "checkin"
            and not self.dialogs.askyesno("确认自动签到授权", SCHEDULE_CONFIRMATION, parent=self.root, default="no")
        ):
            self._sync_schedule()
            return

        previous_known = self.schedule_state_known
        previous_mode = self.current_schedule_mode

        def change() -> str:
            self.backend.set_schedule(enabled, mode=mode)
            try:
                confirmed_mode = self.backend.schedule_mode()
            except DesktopError as error:
                if error.code is DesktopErrorCode.TASK_QUERY_FAILED:
                    raise
                raise DesktopError(DesktopErrorCode.TASK_STATE_UNCERTAIN) from None
            except Exception:
                raise DesktopError(DesktopErrorCode.TASK_STATE_UNCERTAIN) from None
            if (enabled and confirmed_mode != mode) or (not enabled and confirmed_mode is not None):
                raise DesktopError(DesktopErrorCode.TASK_STATE_UNCERTAIN)
            self.current_schedule_mode = confirmed_mode
            return (
                "每日计划任务已启用：" + ("只读检测" if mode == "probe" else "自动签到（会提交）")
                if enabled
                else "每日计划任务已关闭。"
            )

        def changed(success: bool, value: Any) -> None:
            if success:
                self.schedule_state_known = True
            else:
                self.current_schedule_mode = previous_mode
                self.schedule_state_known = (
                    False
                    if value in (DesktopErrorCode.TASK_QUERY_FAILED, DesktopErrorCode.TASK_STATE_UNCERTAIN)
                    else previous_known
                )
            self._sync_schedule()

        self.run("更新计划任务", change, changed)

    def close(self) -> None:
        if self.controller.busy:
            self.dialogs.showwarning(
                "操作进行中", "请等待当前操作结束后再关闭，以免无法确认操作结果。", parent=self.root
            )
            return
        self.root.destroy()


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="西南大学寝室签到助手：默认打开桌面窗口")
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--scheduled", action="store_true", help="运行已明确启用的计划任务")
    modes.add_argument("--self-test", action="store_true", help="仅验证离线依赖，不读取账号或连接学校")
    args = parser.parse_args(argv)
    presentation = DesktopPresentation()
    if sys.platform == "darwin":
        from .macos_backend import MacOSBackend

        if args.scheduled:
            return 1
        backend_factory = MacOSBackend
        presentation = MACOS_PRESENTATION
    else:
        from .desktop_backend import DesktopBackend

        backend_factory = DesktopBackend

    try:
        backend = backend_factory()
        if args.self_test:
            return backend.self_test()
        if args.scheduled:
            return backend.run_scheduled()
        import tkinter as tk

        root = tk.Tk()
        if sys.platform == "darwin":
            DesktopApp(root, backend, presentation)
        else:
            DesktopApp(root, backend)
        root.mainloop()
        return 0
    except Exception as error:
        # No traceback: even authentication exceptions can contain secrets.
        if not args.self_test and not args.scheduled:
            try:
                from tkinter import messagebox

                messagebox.showerror(
                    "无法启动签到助手",
                    ERROR_MESSAGES.get(error.code, SAFE_ERROR) if isinstance(error, DesktopError) else SAFE_ERROR,
                )
            except Exception:
                pass
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
