"""Send one non-sensitive Telegram or email summary for the day's SWU check-in runs."""

from __future__ import annotations

import json
import os
import signal
import stat
import subprocess
import sys
import time
from pathlib import Path

from .status import CheckinStatus, status_message
from .storage import StoredAttempt, parse_run_status
from .telegram_notify import valid_bot_token
from .time_utils import today_shanghai

SUCCESS_CODES = {int(CheckinStatus.SUCCESS), int(CheckinStatus.ALREADY_CHECKED_IN)}
LEAVE_CODE = int(CheckinStatus.ON_LEAVE)
SEND_TIMEOUT = 120
TERMINATE_GRACE = 2
_SYSTEM_STATE_ROOT = Path("/var/lib")


def _stop_send(process: subprocess.Popen) -> None:
    """Stop the original POSIX group only; detached descendants need external containment."""
    if os.name == "posix":
        try:
            os.killpg(process.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        # Do not reap the leader before KILL: keep its PID reserved as the PGID.
        time.sleep(TERMINATE_GRACE)
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        except PermissionError:
            # Darwin can report EPERM for a group containing only an unreaped
            # zombie. Reap the leader, then require proof the entire group is
            # gone; leader exit alone does not prove descendants have stopped.
            process.wait(timeout=TERMINATE_GRACE)
            try:
                os.killpg(process.pid, 0)
            except ProcessLookupError:
                return
            except OSError:
                pass
            # Never send another destructive signal after releasing the PID.
            # A surviving/reused group or inconclusive probe remains a failure.
            raise
    else:
        # The notifier is deployed on Linux; other platforms only kill the child.
        process.kill()
    process.wait(timeout=TERMINATE_GRACE)


def _load_status(path: Path, today: str) -> tuple[tuple[StoredAttempt, ...], str]:
    # The producer controls the directory entry. A FIFO must never block this reader.
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
    try:
        with os.fdopen(os.open(path, flags), "rb") as stream:
            metadata = os.fstat(stream.fileno())
            if not stat.S_ISREG(metadata.st_mode) or metadata.st_size > 16384:
                raise ValueError
            raw = stream.read(16385)
        if len(raw) > 16384:
            raise ValueError
        record = parse_run_status(json.loads(raw.decode("utf-8")))
    except (OSError, ValueError, RecursionError):
        return (), "没有读取到今天的任务结果"
    if record.date != today or not record.attempts:
        return (), "今天没有产生有效的任务结果"
    return record.attempts, ""


def _build_message(attempts: tuple[StoredAttempt, ...], today: str, error: str) -> str:
    if error:
        return f"❌ SWU 宿舍签到未完成\n日期：{today}\n原因：{error}\n请尽快手动检查。"

    successful = [attempt for attempt in attempts if attempt.code in SUCCESS_CODES]
    if successful:
        result = status_message(successful[-1].code)
        return f"✅ SWU 宿舍签到成功\n日期：{today}\n结果：{result}\n今日执行：{len(attempts)} 次"
    if any(attempt.code == LEAVE_CODE for attempt in attempts):
        return f"ℹ️ SWU 宿舍签到：今日无需签到\n日期：{today}\n原因：请假期间\n今日执行：{len(attempts)} 次"

    result = status_message(attempts[-1].code)
    return f"❌ SWU 宿舍签到未完成\n日期：{today}\n最后结果：{result}\n今日执行：{len(attempts)} 次\n请尽快手动检查。"


def _write_marker(path: Path, content: str) -> None:
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as stream:
        stream.write(content)
        stream.flush()
        os.fsync(stream.fileno())


def _prepare_state(private: Path, shared: Path, today: str) -> None:
    if private.resolve().is_relative_to(shared.resolve()):
        raise OSError("private notifier state overlaps producer state")
    private.mkdir(mode=0o700, parents=True, exist_ok=True)
    # DynamicUser StateDirectory may be a systemd-owned link under /var/lib.
    if private == _SYSTEM_STATE_ROOT / "swu-checkin-notify" and private.is_symlink():
        system_parent = _SYSTEM_STATE_ROOT.stat()
        if (
            system_parent.st_uid != 0
            or system_parent.st_mode & 0o022
            or private.resolve() != _SYSTEM_STATE_ROOT / "private" / private.name
        ):
            raise OSError("unexpected notifier state symlink")
        metadata = private.stat()
    else:
        metadata = private.lstat()
    if not stat.S_ISDIR(metadata.st_mode) or (
        os.name == "posix" and (metadata.st_uid != os.geteuid() or metadata.st_mode & 0o077)
    ):
        raise OSError("unsafe notifier state")
    migrated = private / ".legacy-guards-imported"
    if migrated.exists():
        return
    # Never open a legacy marker. Even an empty entry denotes a possible send.
    for suffix in ("", "-email"):
        for prefix in ("notified", "notify-attempt"):
            name = f"{prefix}-{today}{suffix}"
            try:
                (shared / name).lstat()
            except FileNotFoundError:
                continue
            try:
                _write_marker(private / f"notify-attempt-{today}{suffix}", "delivery_unverified\n")
            except FileExistsError:
                pass
    try:
        _write_marker(migrated, "done\n")
    except FileExistsError:
        pass


def main() -> int:
    dry_run = os.getenv("SWUDK_NOTIFY_DRY_RUN") == "1"
    try:
        configured_timeout = os.getenv("SWUDK_NOTIFY_SEND_TIMEOUT")
        send_timeout = SEND_TIMEOUT if configured_timeout is None else int(configured_timeout)
        if configured_timeout is not None and not 30 <= send_timeout <= 180:
            raise ValueError
    except ValueError:
        print("notify stage=config reason=invalid_timeout outcome=not_sent", file=sys.stderr)
        return 2
    state_dir = Path(os.getenv("SWUDK_STATE_DIR", "/var/lib/swu-checkin"))
    today = today_shanghai()
    channel = os.getenv("SWUDK_NOTIFY_CHANNEL", "telegram")
    suffix = "-email" if channel == "email" else ""
    if channel not in {"telegram", "email"}:
        print("notify stage=config reason=invalid_channel outcome=not_sent", file=sys.stderr)
        return 2
    private = Path(os.getenv("SWUDK_NOTIFY_STATE_DIR", "/var/lib/swu-checkin-notify"))
    if not dry_run:
        try:
            _prepare_state(private, state_dir, today)
        except OSError:
            print("notify stage=guard reason=state_error outcome=not_sent", file=sys.stderr)
            return 1
    marker = private / f"notified-{today}{suffix}"
    if not dry_run and marker.exists():
        print(f"{today} CLI 完成标记已存在，跳过；平台送达未核验")
        return 0

    attempts, error = _load_status(state_dir / "status.json", today)
    message = _build_message(attempts, today, error)
    target = os.getenv("SWUDK_NOTIFY_TARGET", "").strip()
    if not target:
        print("通知未配置：缺少 SWUDK_NOTIFY_TARGET", file=sys.stderr)
        return 2

    if channel == "telegram" and not valid_bot_token(os.getenv("SWUDK_TELEGRAM_BOT_TOKEN", "")):
        print("notify stage=config reason=invalid_telegram_token outcome=not_sent", file=sys.stderr)
        return 2
    module = "swu_checkin.email_notify" if channel == "email" else "swu_checkin.telegram_notify"
    command = [sys.executable, "-m", module]
    child_env = os.environ.copy()
    child_env["SWUDK_EMAIL_BODY" if channel == "email" else "SWUDK_TELEGRAM_BODY"] = message

    if not dry_run:
        # Claim before spawning: an interrupted or failed CLI may already have sent.
        # This is a conservative replay quarantine, never a platform delivery receipt.
        attempt = private / f"notify-attempt-{today}{suffix}"
        try:
            _write_marker(attempt, "delivery_unverified\n")
        except FileExistsError:
            print("notify stage=guard reason=attempt_exists outcome=delivery_unverified", file=sys.stderr)
            return 1
        except OSError:
            print("notify stage=guard reason=state_error outcome=not_sent", file=sys.stderr)
            return 1

    started = time.monotonic()
    try:
        # Never retain untrusted CLI output (secrets, unbounded data or held pipes).
        process = subprocess.Popen(
            command,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            start_new_session=os.name == "posix",
            env=child_env,
        )
    except OSError:
        elapsed_ms = min(999999, max(0, int((time.monotonic() - started) * 1000)))
        print(f"notify stage=spawn reason=spawn_error outcome=not_sent elapsed_ms={elapsed_ms}", file=sys.stderr)
        return 1
    try:
        returncode = process.wait(timeout=send_timeout)
    except subprocess.TimeoutExpired:
        reason = "timeout"
        try:
            _stop_send(process)
        except subprocess.TimeoutExpired:
            reason = "cleanup_timeout"
        except OSError:
            # Never render cleanup exceptions: their chained timeout contains
            # the private command. Preserve quarantine and report failure only.
            reason = "cleanup_error"
        elapsed_ms = min(999999, max(0, int((time.monotonic() - started) * 1000)))
        print(
            f"notify stage=send reason={reason} outcome=unknown_after_send elapsed_ms={elapsed_ms}",
            file=sys.stderr,
        )
        return 1
    if returncode != 0:
        elapsed_ms = min(999999, max(0, int((time.monotonic() - started) * 1000)))
        reason = "signal_exit" if returncode < 0 else "nonzero_exit"
        exit_detail = f"signal={-returncode}" if returncode < 0 else f"exit={returncode}"
        print(
            f"notify stage=send reason={reason} outcome=unknown_after_send {exit_detail} elapsed_ms={elapsed_ms}",
            file=sys.stderr,
        )
        return 1

    if dry_run:
        print("notify stage=dry_run outcome=not_sent")
        return 0

    try:
        _write_marker(marker, "sent\n")
    except OSError:
        print("notify stage=state reason=marker_error outcome=delivery_unverified", file=sys.stderr)
        return 1
    print(f"{today} CLI 已退出 0；平台送达未核验")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
