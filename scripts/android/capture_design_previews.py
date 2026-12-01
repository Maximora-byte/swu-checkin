"""Render the four synthetic Android overview layouts on an explicitly selected emulator."""

from __future__ import annotations

import argparse
import io
import re
import statistics
import subprocess
import time
from pathlib import Path
from xml.etree import ElementTree

from PIL import Image

PACKAGE = "io.github.maximorabyte.swucheckin.feasibility"
ACTIVITY = f"{PACKAGE}/io.github.maximorabyte.swucheckin.DesignPreviewActivity"
# Keep logical phone width at 432 dp. The tablet is 1080 dp wide.
VARIANTS = (
    ("light-home", "1080x2400", "400", "1.0", False, False),
    ("dark-home", "1080x2400", "400", "1.0", True, False),
    ("large-text", "1080x2400", "400", "2.0", False, False),
    ("wide-home", "2160x1440", "320", "1.0", False, True),
)


def verify_preview(xml: str, png: bytes, *, dark: bool, wide: bool, size: str) -> None:
    """Check the rendered status card and real navigation bounds in the same frame."""
    root = ElementTree.fromstring(xml)
    nodes = [n for n in root.iter("node") if n.get("package") == PACKAGE]
    if not any("今日待签到" in n.get("text", "") for n in nodes):
        raise ValueError("Synthetic pending status is not on screen")
    with Image.open(io.BytesIO(png)) as frame:
        if frame.format != "PNG" or f"{frame.width}x{frame.height}" != size:
            raise ValueError("Emulator screenshot orientation or size does not match the requested layout")
        image = frame.convert("RGB")

    def bounds(tag: str) -> tuple[int, int, int, int]:
        matches = [n for n in nodes if n.get("resource-id", "").split("/")[-1] == tag]
        if len(matches) != 1:
            raise ValueError(f"Missing or duplicate preview region: {tag}")
        match = re.fullmatch(r"\[(\d+),(\d+)\]\[(\d+),(\d+)\]", matches[0].get("bounds", ""))
        if not match:
            raise ValueError(f"Invalid preview bounds for {tag}")
        left, top, right, bottom = (int(value) for value in match.groups())
        if not (0 <= left < right <= image.width and 0 <= top < bottom <= image.height):
            raise ValueError(f"Off-screen preview region: {tag}")
        return left, top, right, bottom

    card = bounds("status-card")
    action = bounds("primary-action")
    if not (card[0] <= action[0] < action[2] <= card[2] and card[1] <= action[1] < action[3] <= card[3]):
        raise ValueError("Primary action must be visible inside the status card")
    home, account, more = (bounds(f"nav-{name}") for name in ("home", "account", "more"))
    if wide:
        aligned = home[3] <= account[1] and account[3] <= more[1] and max(home[2], account[2], more[2]) <= card[0]
    else:
        aligned = home[2] <= account[0] and account[2] <= more[0] and min(home[1], account[1], more[1]) >= card[3]
    if not aligned:
        raise ValueError("Expected a navigation rail on tablet or a bottom bar on phone")

    # A splash, empty surface or stale screenshot must not pass on XML evidence alone.
    samples = image.crop(card).convert("L").histogram()
    median = statistics.median(image.convert("L").resize((64, 64)).tobytes())
    if (dark and median >= 110) or (not dark and median <= 145):
        raise ValueError("Rendered brightness does not match the requested theme")
    background = samples.index(max(samples))
    if sum(count for value, count in enumerate(samples) if abs(value - background) > 40) < sum(samples) * 0.002:
        raise ValueError("No visible status content inside the status card")


def capture(adb: str, serial: str, output: Path) -> None:
    def command(*args: str) -> bytes:
        return subprocess.run([adb, "-s", serial, *args], check=True, capture_output=True, timeout=45).stdout

    def shell(*args: str) -> str:
        return command("shell", *args).decode("utf-8").strip()

    if shell("getprop", "ro.kernel.qemu") != "1":
        raise ValueError("Preview display overrides require an emulator")

    def saved_override(setting: str) -> str:
        value = re.search(r"Override " + setting + r": (\S+)", shell("wm", setting))
        return value[1] if value else "reset"

    initial_size = saved_override("size")
    initial_density = saved_override("density")
    initial_font = shell("settings", "get", "system", "font_scale")
    output.mkdir(parents=True, exist_ok=True)
    try:
        for name, size, density, font, dark, wide in VARIANTS:
            shell("wm", "size", size)
            shell("wm", "density", density)
            shell("settings", "put", "system", "font_scale", font)
            shell(
                "am", "start", "-W", "-S", "-n", ACTIVITY, "--es", "state", "pending", "--ez", "dark", str(dark).lower()
            )
            for attempt in range(10):
                try:
                    # Some emulator releases report dump failures with a zero exit status.
                    shell("rm", "-f", "/data/local/tmp/swu-design-preview.xml")
                    shell("uiautomator", "dump", "/data/local/tmp/swu-design-preview.xml")
                    xml = shell("cat", "/data/local/tmp/swu-design-preview.xml")
                    png = command("exec-out", "screencap", "-p")
                    verify_preview(xml, png, dark=dark, wide=wide, size=size)
                except (ValueError, ElementTree.ParseError, OSError, subprocess.CalledProcessError):
                    if attempt == 9:
                        raise
                    time.sleep(0.5)
                    continue
                (output / f"{name}.xml").write_text(xml, encoding="utf-8")
                (output / f"{name}.png").write_bytes(png)
                print(f"Verified {name}", flush=True)
                break
    finally:
        shell("wm", "size", initial_size)
        shell("wm", "density", initial_density)
        if initial_font == "null":
            shell("settings", "delete", "system", "font_scale")
        else:
            shell("settings", "put", "system", "font_scale", initial_font)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--serial", required=True)
    parser.add_argument("--adb", default="adb")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    capture(args.adb, args.serial, args.output)
