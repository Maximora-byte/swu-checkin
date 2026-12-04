"""Verify pinned upstream license originals for Rust desktop builds."""

import hashlib
import json
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RUST_LIC_DIR = ROOT / "packaging/rust/licenses"
DESKTOP_TARGETS = (
    "x86_64-pc-windows-msvc",
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
)


def _has_crate_notice(pkg: dict) -> bool:
    folder = Path(pkg["manifest_path"]).parent
    for child in folder.iterdir():
        if child.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE")):
            if child.is_file() or any(p.is_file() for p in child.rglob("*")):
                return True
    if pkg.get("license_file") and (folder / pkg["license_file"]).is_file():
        return True
    return False


def test_pinned_rust_desktop_license_sources_are_intact():
    sources = json.loads((RUST_LIC_DIR / "SOURCES.json").read_text(encoding="utf-8"))
    assert sources["schema_version"] == 1
    declared_files = sources["files"]
    assert declared_files

    disk_files = {p.name for p in RUST_LIC_DIR.iterdir() if p.is_file() and p.name not in {"SOURCES.json", "README.md"}}
    assert disk_files == set(declared_files)

    for name, entry in declared_files.items():
        assert entry["source"].startswith("https://")
        actual = hashlib.sha256((RUST_LIC_DIR / name).read_bytes()).hexdigest()
        assert actual == entry["sha256"]

    crates = sources["crates"]
    assert crates
    for crate_key, filenames in crates.items():
        assert "==" in crate_key and filenames
        for fname in filenames:
            assert fname in declared_files


def test_desktop_targets_have_complete_crate_license_coverage():
    sources = json.loads((RUST_LIC_DIR / "SOURCES.json").read_text(encoding="utf-8"))
    pinned_crates = sources["crates"]

    linked: set[tuple[str, str]] = set()
    for target in DESKTOP_TARGETS:
        for pkg_args in (
            ["-p", "swu-desktop"],
            ["-p", "swu-cli", "--no-default-features"],
        ):
            tree = subprocess.check_output(
                [
                    "cargo",
                    "tree",
                    "--manifest-path",
                    str(ROOT / "Cargo.toml"),
                    "--locked",
                    *pkg_args,
                    "--target",
                    target,
                    "--edges",
                    "normal",
                    "--prefix",
                    "none",
                    "--format",
                    "{p}",
                ],
                text=True,
                encoding="utf-8",
            )
            for line in tree.splitlines():
                if line.strip():
                    name, ver = line.split()[:2]
                    linked.add((name, ver))

    meta = json.loads(
        subprocess.check_output(
            [
                "cargo",
                "metadata",
                "--manifest-path",
                str(ROOT / "Cargo.toml"),
                "--locked",
                "--format-version",
                "1",
            ],
            text=True,
            encoding="utf-8",
        )
    )

    resolved: set[tuple[str, str]] = set()
    missing: list[str] = []
    for pkg in meta["packages"]:
        key = (pkg["name"], "v" + pkg["version"])
        if key not in linked:
            continue
        resolved.add(key)
        if pkg["source"] is None:
            continue
        if not _has_crate_notice(pkg):
            crate_key = f"{pkg['name']}=={pkg['version']}"
            if not pinned_crates.get(crate_key):
                missing.append(crate_key)

    assert resolved == linked
    assert not missing, f"Missing license text and pinned fallback for: {missing}"
