# Build natively on each macOS architecture using scripts/macos/build.sh.
import platform
import tomllib
from pathlib import Path

from PyInstaller.utils.hooks import collect_all, copy_metadata

root = Path(SPECPATH).parents[1]
version = tomllib.loads((root / "pyproject.toml").read_text(encoding="utf-8"))["project"]["version"]
datas = [(str(root / "LICENSE"), "."), (str(root / "docs/macos-desktop.md"), "."), (str(root / "build/macos/metadata"), "build-info")]
datas.append((str(root / "src/swu_checkin/assets"), "swu_checkin/assets"))
binaries = []
hiddenimports = ["tkinter", "tkinter.ttk", "tkinter.messagebox", "_tkinter"]
for package in ("ddddocr", "onnxruntime", "cv2", "numpy", "certifi"):
    package_data, package_binaries, package_imports = collect_all(
        package,
        include_py_files=False,
        filter_submodules=lambda name: not any(part in {"tests", "test", "__pycache__"} for part in name.split(".")),
        exclude_datas=["**/tests/**", "**/test/**", "**/__pycache__/**"],
    )
    datas += package_data
    binaries += package_binaries
    hiddenimports += package_imports
datas += copy_metadata("swu-checkin", recursive=True)
a = Analysis(
    [str(root / "packaging/macos/entrypoint.py")],
    pathex=[],
    binaries=binaries,
    datas=datas,
    hiddenimports=hiddenimports,
    hookspath=[],
    runtime_hooks=[],
    excludes=["pytest", "mypy", "ruff"],
    noarchive=False,
)
pyz = PYZ(a.pure)
exe = EXE(
    pyz, a.scripts, [], exclude_binaries=True, name="SWUCheckin", debug=False,
    bootloader_ignore_signals=False, strip=False, upx=False, console=False,
    disable_windowed_traceback=True, argv_emulation=False,
    target_arch=platform.machine(), codesign_identity=None, entitlements_file=None,
)
coll = COLLECT(exe, a.binaries, a.datas, strip=False, upx=False, name="SWUCheckin")
app = BUNDLE(
    coll,
    name="SWUCheckin.app",
    icon=str(root / "src/swu_checkin/assets/app_icon.png"),
    bundle_identifier="io.github.maximora-byte.swu-checkin.preview",
    info_plist={
        "CFBundleDisplayName": "SWU Check-in Preview",
        "CFBundleShortVersionString": version,
        "CFBundleVersion": version,
        "NSHighResolutionCapable": True,
        "LSMinimumSystemVersion": "15.0",
        "NSHumanReadableCopyright": "Developed by MatchAll; MIT, original copyright retained in bundled LICENSE",
    },
)
