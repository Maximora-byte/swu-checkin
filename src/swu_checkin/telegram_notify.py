"""Send a Telegram notification with private parameters in the HTTPS request body."""

from __future__ import annotations

import http.client
import json
import os
import re
import sys


def valid_bot_token(value: str) -> bool:
    return re.fullmatch(r"[0-9]+:[A-Za-z0-9_-]+", value) is not None


def main() -> int:
    token = os.getenv("SWUDK_TELEGRAM_BOT_TOKEN", "")
    target = os.getenv("SWUDK_NOTIFY_TARGET", "").strip()
    message = os.getenv("SWUDK_TELEGRAM_BODY", "")
    if not valid_bot_token(token) or not target or not message:
        return 2
    if os.getenv("SWUDK_NOTIFY_DRY_RUN") == "1":
        return 0
    # HTTPSConnection validates the server certificate and does not follow redirects.
    connection = http.client.HTTPSConnection("api.telegram.org", timeout=30)
    try:
        body = json.dumps({"chat_id": target, "text": message}).encode("utf-8")
        connection.request("POST", f"/bot{token}/sendMessage", body, {"Content-Type": "application/json"})
        response = connection.getresponse()
        if response.status != 200:
            return 1
        raw = response.read(65537)
        if len(raw) > 65536:
            return 1
        payload = json.loads(raw)
        return 0 if isinstance(payload, dict) and payload.get("ok") is True else 1
    except (OSError, ValueError, http.client.HTTPException, RecursionError):
        print("telegram stage=send outcome=unknown_after_send", file=sys.stderr)
        return 1
    finally:
        connection.close()


if __name__ == "__main__":
    raise SystemExit(main())
