#!/usr/bin/env python3
"""Securely store SWU credentials, probe login, then enable the timer."""

from __future__ import annotations

import argparse
import getpass
import os
import re
import shlex
import subprocess
import sys
import tempfile
from pathlib import Path

CREDENTIAL_DIR = Path("/etc/swu-checkin")
CREDENTIAL_FILE = CREDENTIAL_DIR / "credentials.env"
NOTIFY_FILE = CREDENTIAL_DIR / "notify.env"
_ENVIRONMENT_NAME = re.compile(r"[A-Za-z_][A-Za-z0-9_]*\Z")


def _quote_environment_value(value: str) -> str:
    if "\0" in value or "\n" in value or "\r" in value:
        raise ValueError("凭据不能包含 NUL 或换行符")
    return '"' + value.replace("\\", "\\\\").replace('"', '\\"') + '"'


def _write_credentials(username: str, password: str) -> None:
    CREDENTIAL_DIR.mkdir(mode=0o700, parents=True, exist_ok=True)
    os.chmod(CREDENTIAL_DIR, 0o700)
    content = (
        f"SWUDK_USERNAME={_quote_environment_value(username)}\nSWUDK_PASSWORD={_quote_environment_value(password)}\n"
    )

    descriptor, temporary_name = tempfile.mkstemp(prefix=".credentials.", dir=CREDENTIAL_DIR, text=True)
    try:
        os.fchmod(descriptor, 0o600)
        with os.fdopen(descriptor, "w", encoding="utf-8") as handle:
            handle.write(content)
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(temporary_name, CREDENTIAL_FILE)
        os.chmod(CREDENTIAL_FILE, 0o600)
    except BaseException:
        try:
            os.unlink(temporary_name)
        except FileNotFoundError:
            pass
        raise


def _validate_notify_config(path: Path) -> bool:
    try:
        content = path.read_text(encoding="utf-8")
    except (OSError, UnicodeError):
        return False

    values: dict[str, str] = {}
    for raw_line in content.splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        if "=" not in line:
            return False

        name, raw_value = line.split("=", 1)
        name = name.strip()
        if not _ENVIRONMENT_NAME.fullmatch(name):
            return False

        try:
            parsed_values = shlex.split(raw_value, comments=False, posix=True)
        except ValueError:
            return False
        if len(parsed_values) > 1:
            return False
        values[name] = parsed_values[0] if parsed_values else ""

    if not values.get("SWUDK_NOTIFY_TARGET", "").strip():
        return False
    channel = values.get("SWUDK_NOTIFY_CHANNEL", "telegram")
    return channel == "email" or (
        channel == "telegram"
        and re.fullmatch(r"[0-9]+:[A-Za-z0-9_-]+", values.get("SWUDK_TELEGRAM_BOT_TOKEN", "")) is not None
    )


def _sync_notify_timer() -> None:
    if not NOTIFY_FILE.exists():
        subprocess.run(["systemctl", "disable", "--now", "swu-checkin-notify.timer"], check=True)
        print("未检测到 /etc/swu-checkin/notify.env；Telegram 通知 timer 已保持禁用。")
    elif _validate_notify_config(NOTIFY_FILE):
        subprocess.run(["systemctl", "enable", "--now", "swu-checkin-notify.timer"], check=True)
        print("检测到 Telegram 通知配置，swu-checkin-notify.timer 已启用。")
    else:
        subprocess.run(["systemctl", "disable", "--now", "swu-checkin-notify.timer"], check=True)
        print("Telegram 通知配置无效；swu-checkin-notify.timer 已保持禁用。")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="安全配置 SWU 凭据和 Telegram 通知 timer")
    parser.add_argument(
        "--sync-notify",
        action="store_true",
        help="根据 /etc/swu-checkin/notify.env 启用或禁用 Telegram 通知 timer",
    )
    args = parser.parse_args(argv)

    if os.geteuid() != 0:
        print("请使用 sudo 运行此命令。", file=sys.stderr)
        return 2

    if args.sync_notify:
        _sync_notify_timer()
        return 0

    username = input("西南大学统一身份认证账号：").strip()
    password = getpass.getpass("西南大学统一身份认证密码（输入不显示）：")
    confirmation = getpass.getpass("再次输入密码：")
    if not username or not password:
        print("账号和密码不能为空。", file=sys.stderr)
        return 2
    if password != confirmation:
        print("两次密码不一致，未保存。", file=sys.stderr)
        return 2

    _write_credentials(username, password)
    print("凭据已安全保存，正在执行只读登录探测（不会提交签到）……")
    probe = subprocess.run(["systemctl", "start", "swu-checkin-probe.service"], check=False)
    if probe.returncode != 0:
        print("只读探测失败，定时器未启用。请查看：", file=sys.stderr)
        print("  journalctl -u swu-checkin-probe.service -n 30 --no-pager", file=sys.stderr)
        return 1

    subprocess.run(["systemctl", "enable", "--now", "swu-checkin.timer"], check=True)
    print("只读探测通过，swu-checkin.timer 已启用。")
    _sync_notify_timer()
    subprocess.run(["systemctl", "list-timers", "swu-checkin.timer", "--no-pager"], check=False)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
