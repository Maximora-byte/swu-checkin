"""Verify the exact production preview: persistent cert, manifest, licenses, clean Rust FFI, and ELF alignment."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import subprocess
import tomllib
from pathlib import Path
from zipfile import ZipFile

if __package__:
    from .verify_apk import elf_dynamic_strings, inspect_apk, verify_elf
else:
    from verify_apk import elf_dynamic_strings, inspect_apk, verify_elf

APP_ID = "io.github.maximorabyte.swucheckin"
ROOT = Path(__file__).resolve().parents[2]
VERSION_NAME = "2.0.0"
VERSION_CODE = 11
SYNTHETIC_SYMBOL_MARKERS = (
    "debug_lock_try_once",
    "debug_lock_hold",
    "debug_lock_release",
    "androidcheckinclient_new_synthetic",
    "synthetic_submissions",
    "synthetic_set_state",
    "synthetic_set_student",
    "synthetic_set_unexpected_failure",
    "synthetic_has_cached_token",
)
SYNTHETIC_BYTE_MARKERS = tuple(marker.encode("ascii") for marker in SYNTHETIC_SYMBOL_MARKERS)


def verify_manifest(text: str) -> None:
    if not re.search(
        rf"^package: name='{re.escape(APP_ID)}' versionCode='{VERSION_CODE}' versionName='{re.escape(VERSION_NAME)}'",
        text,
        re.MULTILINE,
    ):
        raise ValueError("unexpected release package or version")
    if "application-debuggable" in text:
        raise ValueError("production preview must not be debuggable")
    minimum = re.findall(r"^(?:sdkVersion|minSdkVersion):'(\d+)'$", text, re.MULTILINE)
    target = re.findall(r"^targetSdkVersion:'(\d+)'$", text, re.MULTILINE)
    if minimum != ["24"] or target != ["36"]:
        raise ValueError("unexpected supported Android SDK range")


def certificate_digest(text: str) -> str:
    matches = re.findall(r"^Signer #1 certificate SHA-256 digest: ([a-fA-F0-9]{64})$", text, re.MULTILINE)
    if len(matches) != 1 or re.search(r"^Signer #[2-9]", text, re.MULTILINE):
        raise ValueError("expected exactly one APK signing certificate")
    return matches[0].lower()


def _expected_project_version() -> str:
    cargo_manifest = ROOT / "Cargo.toml"
    if cargo_manifest.is_file():
        return tomllib.loads(cargo_manifest.read_text(encoding="utf-8"))["workspace"]["package"]["version"]
    return "3.0.0"


def _reject_synthetic_symbols(data: bytes) -> None:
    if any(marker in data for marker in SYNTHETIC_BYTE_MARKERS):
        raise ValueError("synthetic-test symbols in production native library")
    for symbol in elf_dynamic_strings(data):
        lowered = symbol.lower()
        if any(marker in lowered for marker in SYNTHETIC_SYMBOL_MARKERS):
            raise ValueError("synthetic-test symbols in production native library")


def verify(args: argparse.Namespace) -> dict:
    inventory = inspect_apk(args.apk)
    tools = args.sdk / "build-tools" / "35.0.0"
    suffix = ".exe" if os.name == "nt" else ""

    def run(*command: object) -> str:
        return subprocess.run([str(part) for part in command], check=True, capture_output=True, encoding="utf-8").stdout

    badging = run(tools / f"aapt2{suffix}", "dump", "badging", args.apk)
    verify_manifest(badging)
    manifest = run(tools / f"aapt2{suffix}", "dump", "xmltree", args.apk, "--file", "AndroidManifest.xml")
    if any(component in manifest for component in ("LockProbeService", "DesignPreviewActivity")):
        raise ValueError("debug component in production APK")
    signature = run(
        args.java, "-jar", tools / "lib" / "apksigner.jar", "verify", "--verbose", "--print-certs", args.apk
    )
    digest = certificate_digest(signature)
    expected = hashlib.sha256(args.certificate.read_bytes()).hexdigest()
    if digest != expected:
        raise ValueError("APK does not use the expected persistent certificate")
    run(tools / f"zipalign{suffix}", "-c", "-P", "16", "4", args.apk)
    native = {}

    def inspect(name: str, data: bytes) -> None:
        lowered = name.lower()
        if any(marker in lowered for marker in ("android_lock_probe", "android_demo", "chaquopy", "libpython", ".imy")):
            raise ValueError("debug or legacy runtime artifact in production APK")
        if data.startswith(b"\x7fELF"):
            verify_elf(data)
            _reject_synthetic_symbols(data)
            native[name] = hashlib.sha256(data).hexdigest()

    expected_version = _expected_project_version()
    expected_cargo_lock_sha256 = hashlib.sha256((ROOT / "Cargo.lock").read_bytes()).hexdigest()

    with ZipFile(args.apk) as apk:
        try:
            provenance = json.loads(apk.read("assets/BUILD-INFO.json"))
        except (KeyError, ValueError) as exc:
            raise ValueError("signed preview requires embedded source provenance") from exc
        commit = subprocess.check_output(["git", "-C", str(ROOT), "rev-parse", "HEAD"], text=True).strip()
        tree = subprocess.check_output(["git", "-C", str(ROOT), "rev-parse", "HEAD^{tree}"], text=True).strip()
        if subprocess.check_output(["git", "-C", str(ROOT), "status", "--porcelain"], text=True).strip():
            raise ValueError("signed preview verification requires a clean source checkout")
        if (
            provenance.get("source_commit") != commit
            or provenance.get("source_tree") != tree
            or provenance.get("source_dirty") is not False
            or provenance.get("project_version") != expected_version
            or provenance.get("android_version") != VERSION_NAME
            or provenance.get("android_version_code") != VERSION_CODE
            or provenance.get("developer") != "MatchAll"
            or provenance.get("preview") is not False
            or provenance.get("cargo_lock_sha256") != expected_cargo_lock_sha256
        ):
            raise ValueError("signed preview source or version does not match reviewed checkout")
        for name in apk.namelist():
            inspect(name, apk.read(name))
    if not native:
        raise ValueError("missing packaged native libraries")
    return {
        "passed": True,
        "application_id": APP_ID,
        "version_name": VERSION_NAME,
        "version_code": VERSION_CODE,
        "debuggable": False,
        "certificate_sha256": digest,
        "apk_sha256": hashlib.sha256(args.apk.read_bytes()).hexdigest(),
        "inventory": inventory,
        "native_16kb_alignment": native,
        "provenance": provenance,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--apk", type=Path, required=True)
    parser.add_argument("--sdk", type=Path, required=True)
    parser.add_argument("--java", type=Path, required=True)
    parser.add_argument("--certificate", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    result = verify(args)
    args.output.write_text(json.dumps(result, indent=2, sort_keys=True) + "\n", encoding="utf-8")
