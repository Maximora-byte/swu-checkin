"""Capture native desktop overview evidence with an offline backend and a synthetic pending task."""

from __future__ import annotations

import argparse
import ctypes
import sys
import time
import tkinter as tk
from pathlib import Path

from PIL import Image, ImageColor, ImageGrab

from swu_checkin.desktop import MACOS_PRESENTATION, DesktopApp
from swu_checkin.models import CheckinResult
from swu_checkin.status import CheckinStatus


class PreviewBackend:
    """Only local configuration and the synthetic read-only query are available."""

    def load_credentials(self) -> None:
        return None

    def schedule_mode(self) -> None:
        return None

    def probe(self, username: str, password: str) -> CheckinResult:
        if (username, password) != ("demo.student", "preview"):
            raise ValueError("Unexpected preview account")
        return CheckinResult.from_status(CheckinStatus.PROBE_PENDING, attempts=1, duration_ms=420, mode="probe")


def wait_for_window(app: DesktopApp) -> None:
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        app.root.update()
        if app.root.winfo_viewable() and not app.controller.busy:
            app.root.update_idletasks()
            return
        time.sleep(0.02)
    raise RuntimeError("The synthetic desktop window did not become ready")


def window_image(root: tk.Tk) -> Image.Image:
    if sys.platform == "win32":
        window = ctypes.windll.user32.GetParent(root.winfo_id()) or root.winfo_id()
        return ImageGrab.grab(window=window).convert("RGB")
    # Tk and Pillow both take coordinates in logical screen points on Retina displays.
    # Capture only the client rectangle of this frontmost synthetic window.
    x, y = root.winfo_rootx(), root.winfo_rooty()
    return ImageGrab.grab(bbox=(x, y, x + root.winfo_width(), y + root.winfo_height())).convert("RGB")


def capture(variant: str, destination: Path) -> None:
    if sys.platform not in {"win32", "darwin"}:
        raise RuntimeError("Desktop evidence requires Windows or macOS")
    if sys.platform == "win32":
        ctypes.windll.user32.SetProcessDPIAware()
    root = tk.Tk()
    mac = sys.platform == "darwin"
    app = DesktopApp(root, PreviewBackend(), MACOS_PRESENTATION if mac else None, dark=variant == "dark")
    wide = variant != "narrow"
    dpi = root.winfo_fpixels("1i")
    width = min(int(dpi * (11 if wide else 6)), root.winfo_screenwidth() - 16)
    height = min(int(dpi * 7), root.winfo_screenheight() - 100)
    root.geometry(f"{width}x{height}+8+32")
    root.lift()
    root.focus_force()
    wait_for_window(app)
    app.username.set("demo.student")
    app.password.set("preview")
    app.probe()
    wait_for_window(app)
    if not app.overview.pending or app.view.wide != wide:
        raise RuntimeError(f"Unexpected overview state or layout for {variant}")

    # Exercise the real Tk widgets while the test backend exposes no submit action.
    app.view.nav_buttons["account"].invoke()
    app.view.nav_buttons["home"].invoke()
    # Tk maps the selected page on the next idle pass. A real user can only
    # Tab to its primary control after that point. Other windows may currently
    # own OS input focus, so also verify the focus target retained by this toplevel.
    root.update()
    if not app.view.primary.winfo_viewable():
        raise RuntimeError("Primary button is hidden after returning to the overview")
    app.view.primary.focus_set()
    root.update()
    if root.focus_lastfor() != app.view.primary:
        raise RuntimeError("Primary button could not receive keyboard focus")

    # Record the overview at its initial reading position after the focus traversal.
    # Aqua may scroll the content when the previously focused page is unmapped.
    app.view.canvas.yview_moveto(0)
    root.update()
    if app.view.canvas.yview()[0] > 0.001:
        raise RuntimeError("Overview did not return to its initial scroll position")

    # The OS window compositor can update slightly after Tk reports its geometry.
    expected = ImageColor.getrgb(app.view.colors["background"])
    for attempt in range(10):
        root.update()
        image = window_image(root)
        palette = image.resize((100, 100)).getcolors(10000) or []
        if len(palette) > 16 and any(
            max(abs(a - b) for a, b in zip(rgb, expected, strict=True)) <= 5 and count > 200 for count, rgb in palette
        ):
            break
        if attempt == 9:
            raise RuntimeError(f"The {variant} window did not render its theme")
        time.sleep(0.15)

    destination.parent.mkdir(parents=True, exist_ok=True)
    image.save(destination)
    if mac:
        # Exercise the Tcl command Aqua invokes from the standard application Quit menu.
        root.tk.call(MACOS_PRESENTATION.native_quit_command)
    else:
        app.close()
    try:
        still_open = root.winfo_exists()
    except tk.TclError:
        still_open = False
    if still_open:
        raise RuntimeError("The native close handler did not destroy the window")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("variant", choices=("light", "dark", "narrow"))
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    capture(args.variant, args.destination)
