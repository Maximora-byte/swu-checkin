"""Render the four synthetic Android overview layouts on an explicitly selected emulator."""

from __future__ import annotations

import argparse
import io
import re
import statistics
import subprocess
import time
from itertools import groupby
from pathlib import Path
from xml.etree import ElementTree

from PIL import Image, ImageFilter

PACKAGE = "io.github.maximorabyte.swucheckin.feasibility"
ACTIVITY = f"{PACKAGE}/io.github.maximorabyte.swucheckin.DesignPreviewActivity"
# Phone captures keep the boot density. The last variant exercises the 1080 dp tablet layout.
VARIANTS = (
    ("light-home", "1.0", False, False),
    ("dark-home", "1.0", True, False),
    ("large-text", "2.0", False, False),
    ("wide-home", "1.0", False, True),
)


def _ink_spans(projection: list[int]) -> list[tuple[int, int]]:
    """Return the nonempty half-open intervals of a binary image projection."""
    spans = []
    for ink, pixels in groupby(enumerate(projection), key=lambda item: bool(item[1])):
        if ink:
            indices = [i for i, _ in pixels]
            spans.append((indices[0], indices[-1] + 1))
    return spans


def verify_status_bar(image: Image.Image, height: int) -> None:
    """Inspect the clock and notification area of this emulator's real SystemUI."""
    if not 0 < height < image.height:
        raise ValueError("Missing SystemUI status bar above the overview")
    # The preview's left-hand clock and notifications sit on a flat surface.
    # Ignore the separate right-hand connectivity/battery cluster.
    band = image.crop((0, 0, image.width // 2, height)).convert("L")
    tones = band.histogram()
    background = tones.index(max(tones))
    ink = band.point(lambda value: 255 if abs(value - background) >= 48 else 0)
    area = ink.getbbox()
    if not area:
        raise ValueError("The SystemUI clock is missing")
    if area[0] == 0 or area[1] == 0 or area[3] == height:
        raise ValueError("SystemUI clock or notification ink is clipped at a status bar edge")

    # Ignore faint anti-alias pixels when separating adjacent digits; the edge
    # check above deliberately kept them. Adapt to the actual light/dark contrast.
    low, high = band.getextrema()
    threshold = max(48, round(max(background - low, high - background) * 0.55))
    ink = band.point(lambda value: 255 if abs(value - background) >= threshold else 0)
    runs = _ink_spans(ink.getprojection()[0])
    glyphs = [ink.crop((left, 0, right, height)) for left, right in runs]
    # Locate the two dots between hours and minutes without recognizing digits,
    # hard-coding a time or depending on the font size. Hours can have either width.
    colon = next((i for i in (1, 2) if i < len(glyphs) and len(_ink_spans(glyphs[i].getprojection()[1])) == 2), None)
    if colon is None or len(glyphs) < colon + 3:
        raise ValueError("The SystemUI clock does not have distinct hour and minute digits")
    minutes_end = colon + 3
    digit_boxes = [glyph.getbbox() for i, glyph in enumerate(glyphs[:minutes_end]) if i != colon]
    tops = [box[1] for box in digit_boxes]
    bottoms = [box[3] for box in digit_boxes]
    typical_height = statistics.median(b - t for t, b in zip(tops, bottoms, strict=True))
    # Digits share one baseline. A notification drawn into a digit makes the
    # column run taller or wider, even when neither mark touches the screen edge.
    tolerance = max(2, typical_height * 0.2)
    if (
        max(tops) - min(tops) > tolerance
        or max(bottoms) - min(bottoms) > tolerance
        or any(box[2] - box[0] > typical_height for box in digit_boxes)
    ):
        raise ValueError("SystemUI notification overlaps a clock digit")
    if len(runs) > minutes_end:
        gap = runs[minutes_end][0] - runs[minutes_end - 1][1]
        if gap < max(2, typical_height * 0.16):
            raise ValueError("SystemUI clock and notification have insufficient separation")


def verify_preview(
    xml: str, png: bytes, *, dark: bool, wide: bool, size: str, normal_date_height: int | None = None
) -> int:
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

    # The scroll viewport begins at the actual safe inset, including when the
    # emulator rotates. Derive the bar height from this frame instead of a dp guess.
    viewport = next((n for n in nodes if n.get("class") == "android.widget.ScrollView"), None)
    viewport_bounds = re.fullmatch(
        r"\[\d+,(\d+)\]\[\d+,\d+\]", viewport.get("bounds", "") if viewport is not None else ""
    )
    if not viewport_bounds:
        raise ValueError("Cannot locate the overview viewport below SystemUI")
    verify_status_bar(image, int(viewport_bounds[1]))

    date = image.crop(bounds("today-date")).convert("L")
    histogram = date.histogram()
    backdrop = histogram.index(max(histogram))
    ink = date.point(lambda value: 255 if abs(value - backdrop) >= 48 else 0).getbbox()
    if ink is None:
        raise ValueError("The visible date label is missing")
    date_height = ink[3] - ink[1]
    # Android applies nonlinear font scaling. Require visible enlargement
    # against the same device's normal portrait frame, not exactly 2x pixels.
    if normal_date_height is not None and date_height < normal_date_height * 1.4:
        raise ValueError("The large-text frame still shows a normal-size date label")
    return date_height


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
    tablet_density_applied = False
    normal_date_height = None
    output.mkdir(parents=True, exist_ok=True)
    try:
        shell("wm", "size", "reset")
        shell("settings", "put", "system", "accelerometer_rotation", "0")
        for name, font, dark, wide in VARIANTS:
            rotate = (native_width > native_height) != wide
            width, height = (native_height, native_width) if rotate else (native_width, native_height)
            size = f"{width}x{height}"
            if wide:
                # Set the tablet density before rotation so SystemUI lays out the
                # clock and existing notification in the new landscape configuration.
                tablet_density_applied = True
                shell("wm", "density", str(round(width * 160 / 1080)))
            shell("settings", "put", "system", "user_rotation", "1" if rotate else "0")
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
                    date_height = verify_preview(
                        xml,
                        png,
                        dark=dark,
                        wide=wide,
                        size=size,
                        normal_date_height=normal_date_height if name == "large-text" else None,
                    )
                    if name == "light-home":
                        normal_date_height = date_height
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
        if tablet_density_applied:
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
