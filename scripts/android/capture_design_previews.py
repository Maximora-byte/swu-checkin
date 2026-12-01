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

from PIL import Image, ImageFilter

PACKAGE = "io.github.maximorabyte.swucheckin.feasibility"
ACTIVITY = f"{PACKAGE}/io.github.maximorabyte.swucheckin.DesignPreviewActivity"
# Match the density to the native framebuffer so XML and screenshot bounds agree.
VARIANTS = (
    ("light-home", 432, "1.0", False, False),
    ("dark-home", 432, "1.0", True, False),
    ("large-text", 432, "2.0", False, False),
    ("wide-home", 1080, "1.0", False, True),
)


def verify_preview(xml: str, png: bytes, *, dark: bool, wide: bool, size: str) -> None:
    """Check the rendered status card and real navigation bounds in the same frame."""
    root = ElementTree.fromstring(xml)
    nodes = [n for n in root.iter("node") if n.get("package") == PACKAGE]
    if not any("今日待签到" in n.get("text", "") for n in nodes):
        raise ValueError("Synthetic pending status is not on screen")
    with Image.open(io.BytesIO(png)) as frame:
        if frame.format != "PNG" or f"{frame.width}x{frame.height}" != size:
            raise ValueError(f"Expected {size} PNG, got {frame.format} {frame.width}x{frame.height}")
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

    artwork = image.crop(bounds("campus-art")).convert("L")
    artwork.thumbnail((160, 100))
    # Exclude the filter's outside border. An empty gradient lacks the interior
    # edges formed by the campus illustration even if the surrounding text renders.
    edges = artwork.filter(ImageFilter.FIND_EDGES).crop((1, 1, artwork.width - 1, artwork.height - 1))
    counts = edges.histogram()
    if sum(counts[24:]) < max(1, sum(counts) * 0.008):
        raise ValueError("Campus illustration is missing from its rendered region")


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

    physical = re.search(r"Physical size: (\d+)x(\d+)", shell("wm", "size"))
    if not physical:
        raise ValueError("Cannot read the native emulator framebuffer size")
    native_width, native_height = map(int, physical.groups())
    saved_settings = {
        key: shell("settings", "get", "system", key)
        for key in ("font_scale", "user_rotation", "accelerometer_rotation")
    }
    initial_size = saved_override("size")
    initial_density = saved_override("density")
    output.mkdir(parents=True, exist_ok=True)
    try:
        shell("wm", "size", "reset")
        shell("settings", "put", "system", "accelerometer_rotation", "0")
        for name, logical_width, font, dark, wide in VARIANTS:
            rotate = (native_width > native_height) != wide
            width, height = (native_height, native_width) if rotate else (native_width, native_height)
            size = f"{width}x{height}"
            shell("settings", "put", "system", "user_rotation", "1" if rotate else "0")
            shell("wm", "density", str(round(width * 160 / logical_width)))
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
                    if attempt == 9:
                        (output / f"{name}-last.xml").write_text(xml, encoding="utf-8")
                        (output / f"{name}-last.png").write_bytes(png)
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
        for key, value in saved_settings.items():
            if value == "null":
                shell("settings", "delete", "system", key)
            else:
                shell("settings", "put", "system", key, value)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--serial", required=True)
    parser.add_argument("--adb", default="adb")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    capture(args.adb, args.serial, args.output)
