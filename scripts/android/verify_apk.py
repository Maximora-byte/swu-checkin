"""Check APK ABIs, excluded OCR packages, 16 KB ELF alignment, and actual distribution notices."""

from __future__ import annotations

import argparse
import hashlib
import json
import struct
from io import BytesIO
from pathlib import Path
from zipfile import ZipFile, is_zipfile

ROOT = Path(__file__).resolve().parents[2]
LICENSE_ASSETS = ROOT / "android/app/src/main/assets/licenses"
INVENTORY_PATH = "assets/licenses/inventory.json"
REQUIRED_ABIS = ["arm64-v8a", "x86_64"]
FORBIDDEN_PATH_MARKERS = (
    "ddddocr",
    "onnxruntime",
    "opencv",
    "pillow",
    "pil/",
    "swu_ocr",
    "swu-ocr",
    "ort-sys",
    "ort_sys",
    "slint",
)
FORBIDDEN_RUNTIME_MARKERS = ("chaquopy", "libpython", ".imy")
FORBIDDEN_NATIVE_SYMBOL_SUBSTRINGS = ("onnxruntime", "ort_sys", "swu_ocr", "slint")
FORBIDDEN_NATIVE_BYTES = (b"OrtGetApiBase", b"OrtGetVersion", b"libonnxruntime")


def verify_elf(data: bytes) -> None:
    """Validate little-endian 64-bit ELF format and 16 KB PT_LOAD segment alignment."""
    if data[:6] != b"\x7fELF\x02\x01":
        raise ValueError("expected little-endian 64-bit ELF")
    offset = struct.unpack_from("<Q", data, 32)[0]
    size, count = struct.unpack_from("<HH", data, 54)
    if size != 56 or not count or offset + size * count > len(data):
        raise ValueError("invalid ELF program headers")
    loads = 0
    for index in range(count):
        kind, _, file_offset, address, _, _, _, alignment = struct.unpack_from("<IIQQQQQQ", data, offset + index * size)
        if kind == 1:
            loads += 1
            if alignment < 16384 or file_offset % 16384 != address % 16384:
                raise ValueError("ELF load segment is not 16 KB aligned")
    if not loads:
        raise ValueError("ELF has no load segments")


def elf_dynamic_strings(data: bytes) -> list[str]:
    """Extract strings from ELF64 dynamic string tables when section headers are present."""
    if len(data) < 64 or data[:6] != b"\x7fELF\x02\x01":
        return []
    sh_offset = struct.unpack_from("<Q", data, 40)[0]
    sh_entsize, sh_num = struct.unpack_from("<HH", data, 58)
    if not sh_offset or not sh_num:
        return []
    if sh_entsize < 64 or sh_offset + sh_entsize * sh_num > len(data):
        raise ValueError("invalid ELF section headers")
    sections = [struct.unpack_from("<IIQQQQIIQQ", data, sh_offset + index * sh_entsize) for index in range(sh_num)]
    strings: list[str] = []
    for sh_type, _flags, _addr, _off, _sz, sh_link, *_rest in sections:
        if sh_type == 11 and sh_link < len(sections):
            target = sections[sh_link]
            if target[0] == 3:  # SHT_STRTAB
                str_off, str_size = target[3], target[4]
                if str_off + str_size <= len(data):
                    raw = data[str_off : str_off + str_size]
                    strings.extend(part.decode("utf-8", errors="ignore") for part in raw.split(b"\x00") if part)
    return strings


def check_no_forbidden_native_symbols(data: bytes) -> None:
    """Reject desktop OCR or GUI symbols inside ELF libraries without false-matching probe literals."""
    if any(marker in data for marker in FORBIDDEN_NATIVE_BYTES):
        raise ValueError("unexpected desktop OCR dependency")
    for symbol in elf_dynamic_strings(data):
        lowered = symbol.lower()
        if any(marker in lowered for marker in FORBIDDEN_NATIVE_SYMBOL_SUBSTRINGS):
            raise ValueError("unexpected desktop OCR dependency")


def verify_licenses(archive: ZipFile) -> dict[str, int]:
    """Trust reviewed repository inputs, never checksums supplied only by an APK."""
    expected_bytes = (LICENSE_ASSETS / "inventory.json").read_bytes()
    if INVENTORY_PATH not in archive.namelist() or archive.read(INVENTORY_PATH) != expected_bytes:
        raise ValueError("missing or changed license inventory")
    inventory = json.loads(expected_bytes)

    def read(path: str) -> bytes:
        try:
            return archive.read(path)
        except KeyError as exc:
            raise ValueError(f"missing distribution notice/runtime file: {path}") from exc

    for record in inventory["license_files"]:
        data = read(record["path"])
        if hashlib.sha256(data).hexdigest() != record["sha256"]:
            raise ValueError(f"changed distribution notice/runtime file: {record['path']}")

    expected_license_paths = {record["path"] for record in inventory["license_files"]}
    expected_assets = expected_license_paths | {INVENTORY_PATH}
    actual_assets = {
        name for name in archive.namelist() if name.startswith("assets/licenses/") and not name.endswith("/")
    }
    if actual_assets != expected_assets:
        raise ValueError("unreviewed license asset set")

    rust_crates = inventory.get("rust_crates")
    if not isinstance(rust_crates, list) or not rust_crates:
        raise ValueError("missing Rust crate license mapping")
    for crate in rust_crates:
        crate_files = crate.get("license_files")
        if (
            not crate.get("name")
            or not crate.get("version")
            or not crate.get("license")
            or not crate_files
            or not set(crate_files) <= expected_license_paths
        ):
            raise ValueError(f"incomplete Rust crate license mapping: {crate.get('name', '<unknown>')}")

    expected_native = {item["path"] for item in inventory["native_files"]}
    actual_native = {name for name in archive.namelist() if name.endswith(".so")}
    if actual_native != expected_native:
        raise ValueError("unreviewed native distribution set")
    for item in inventory["native_files"]:
        data = read(item["path"])
        if item.get("built_from_source"):
            verify_elf(data)
            check_no_forbidden_native_symbols(data)
        elif hashlib.sha256(data).hexdigest() != item["sha256"]:
            raise ValueError(f"changed distribution notice/runtime file: {item['path']}")

    return {
        "license_assets": len(inventory["license_files"]),
        "rust_crates": len(rust_crates),
        "native_files": len(inventory["native_files"]),
        "maven_components": len(inventory["maven_components"]),
    }


def inspect_apk(path: Path) -> dict[str, object]:
    """Verify dual 64-bit ABIs, Rust UniFFI/JNA libraries, 16 KB alignment, OCR exclusion, and notices."""
    with ZipFile(path) as archive:
        names = archive.namelist()
        if len(names) != len(set(names)):
            raise ValueError("duplicate APK entries")

        packaged_names = list(names)
        for name in names:
            if name.endswith((".imy", ".zip")):
                raw = BytesIO(archive.read(name))
                if is_zipfile(raw):
                    with ZipFile(raw) as nested_zip:
                        packaged_names.extend(nested_zip.namelist())

        for name in packaged_names:
            lowered = name.lower()
            if any(marker in lowered for marker in FORBIDDEN_PATH_MARKERS):
                raise ValueError("unexpected desktop OCR dependency")
            if any(marker in lowered for marker in FORBIDDEN_RUNTIME_MARKERS):
                raise ValueError("unexpected legacy Python or Chaquopy runtime artifact")

        abis = sorted({name.split("/")[1] for name in names if name.startswith("lib/") and len(name.split("/")) >= 3})
        if abis != REQUIRED_ABIS:
            raise ValueError("expected exactly two 64-bit ABIs")
        for abi in abis:
            if f"lib/{abi}/libswu_android_ffi.so" not in names:
                raise ValueError("missing Rust UniFFI runtime")
            if f"lib/{abi}/libjnidispatch.so" not in names:
                raise ValueError("missing JNA dispatch library")

        for name in names:
            if name.endswith(".so"):
                data = archive.read(name)
                verify_elf(data)
                check_no_forbidden_native_symbols(data)

        licenses = verify_licenses(archive)
    return {
        "abis": abis,
        "runtime": "rust-uniffi",
        "desktop_ocr_excluded": True,
        "size_bytes": path.stat().st_size,
        "distribution_notices": licenses,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("apk", type=Path)
    args = parser.parse_args()
    print(json.dumps(inspect_apk(args.apk), sort_keys=True))
