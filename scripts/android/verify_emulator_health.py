"""Check end-of-run health on the disposable Android 16 KiB guest."""

import argparse
import re
from pathlib import Path


def verify(start_pid: str, end_pid: str, crash_log: str) -> None:
    if not start_pid.isdecimal() or int(start_pid) <= 0 or end_pid != start_pid:
        raise ValueError(f"system_server changed or disappeared (start={start_pid!r}, end={end_pid!r})")
    for line in crash_log.splitlines():
        if re.search(r"\bFatal signal \d+\b|\bFATAL EXCEPTION\b|\bDEBUG\s*:\s*Cmdline:", line):
            raise ValueError(f"Fatal event in the Android guest: {line}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("start_pid")
    parser.add_argument("end_pid")
    parser.add_argument("crash_log", type=Path)
    args = parser.parse_args()
    verify(args.start_pid, args.end_pid, args.crash_log.read_text(encoding="utf-8", errors="replace"))
    print("16 KiB guest kept its system_server and recorded no fatal events.")
