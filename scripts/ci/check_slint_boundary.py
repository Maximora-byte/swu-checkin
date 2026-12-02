"""Reject Slint dependencies anywhere in non-desktop Cargo dependency trees."""

import subprocess
import sys


def main():
    roots = ("swu-core", "swu-platform", "swu-ocr", "swu-notify", "swu-cli", "swu-android-ffi")
    cmd = ["cargo", "tree", "--locked", "--all-features", "--target", "all", "--prefix", "none", "--format", "{p}"]
    for root in roots:
        cmd.extend(["-p", root])
    tree = subprocess.run(cmd, capture_output=True, text=True, check=True)
    names = {line.split()[0] for line in tree.stdout.splitlines() if line.strip()}
    forbidden = sorted(name for name in names if name == "slint" or name.startswith(("slint-", "i-slint-")))
    if forbidden:
        print("Slint dependency outside the desktop crates:", ", ".join(forbidden), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
