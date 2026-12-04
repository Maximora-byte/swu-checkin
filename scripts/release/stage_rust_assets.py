"""Stage verified Rust release preflight packages without executing built binaries.

Fails closed on any missing or mismatched provenance, SHA-256 manifest,
archive member path, unexpected symlink, license inventory, OCR asset,
GLIBC ceiling, or archive size budget breach.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import shutil
import tarfile
import zipfile
from pathlib import Path, PurePosixPath, PureWindowsPath
from typing import Any


def safe_archive_path(artifact: Path, name: str) -> PurePosixPath:
    """Check portable archive names independently of the verifier's host OS.

    Reject Windows roots, drive-relative names and alternate separators too: those
    acquire different meanings when an archive is opened on Windows. Colons also
    create NTFS alternate data streams.
    """
    path = PurePosixPath(name)
    windows_path = PureWindowsPath(name)
    if (
        not name
        or any(ord(char) < 32 or ord(char) == 127 for char in name)
        or "\\" in name
        or ":" in name
        or path.is_absolute()
        or windows_path.drive
        or windows_path.root
        or ".." in path.parts
        or path == PurePosixPath(".")
        or any(part.endswith((".", " ")) for part in path.parts)
    ):
        raise RuntimeError(f"unsafe archive path in {artifact.name}")
    return path


ROOT = Path(__file__).resolve().parents[2]
MIB = 1024 * 1024

MAX_LINUX_NO_OCR_BYTES = 6 * MIB
MAX_LINUX_WITH_OCR_BYTES = 25 * MIB
MAX_WINDOWS_PORTABLE_BYTES = 35 * MIB
MAX_MACOS_APP_BYTES = 35 * MIB
MAX_MACOS_CLI_BYTES = 6 * MIB
MAX_UNPACKED_ARCHIVE_BYTES = 256 * MIB
MAX_GLIBC_VERSION = (2, 28)

REQUIRED_OCR_COMPONENTS = frozenset({"Microsoft.ML.OnnxRuntime", "ddddocr"})
REQUIRED_OCR_FILES = ("common_old.onnx", "charset.json", "ocr-manifest.json")

_SHA256_RE = re.compile(r"[0-9a-f]{64}")
_SHA256_CASE_RE = re.compile(r"[0-9a-fA-F]{64}")
_FORBIDDEN_PARTS = frozenset({".git", ".pytest_cache", ".venv", "__pycache__", "secrets"})
_FORBIDDEN_NAMES = frozenset({".env", "auth-token-cache", "credentials.env", "notify.env", "status.json"})
_FORBIDDEN_SUFFIXES = frozenset({".key", ".pem"})

_LINUX_TARGETS = {
    "x86_64": "x86_64-unknown-linux-gnu",
    "aarch64": "aarch64-unknown-linux-gnu",
}


class _VerifiedAsset:
    __slots__ = ("source", "platform", "kind", "ocr_bundled", "provenance")

    def __init__(
        self,
        source: Path,
        platform: str,
        kind: str,
        ocr_bundled: bool,
        provenance: dict[str, Any],
    ) -> None:
        self.source = source
        self.platform = platform
        self.kind = kind
        self.ocr_bundled = ocr_bundled
        self.provenance = provenance


class _VerifiedLinux:
    __slots__ = (
        "asset",
        "tag_key",
        "label_prefix",
        "metrics",
        "build_info_bytes",
        "license_inventory_bytes",
        "budget_bytes",
    )

    def __init__(
        self,
        asset: _VerifiedAsset,
        tag_key: str,
        label_prefix: str,
        metrics: dict[str, Any],
        build_info_bytes: bytes,
        license_inventory_bytes: bytes,
        budget_bytes: int,
    ) -> None:
        self.asset = asset
        self.tag_key = tag_key
        self.label_prefix = label_prefix
        self.metrics = metrics
        self.build_info_bytes = build_info_bytes
        self.license_inventory_bytes = license_inventory_bytes
        self.budget_bytes = budget_bytes


class _VerifiedMacOS:
    __slots__ = ("app_asset", "cli_asset", "arch", "build_info_bytes", "license_inventory_bytes")

    def __init__(
        self,
        app_asset: _VerifiedAsset,
        cli_asset: _VerifiedAsset,
        arch: str,
        build_info_bytes: bytes,
        license_inventory_bytes: bytes,
    ) -> None:
        self.app_asset = app_asset
        self.cli_asset = cli_asset
        self.arch = arch
        self.build_info_bytes = build_info_bytes
        self.license_inventory_bytes = license_inventory_bytes


class _VerifiedWindows:
    __slots__ = ("portable_asset", "installer_asset", "build_info_bytes", "license_inventory_bytes")

    def __init__(
        self,
        portable_asset: _VerifiedAsset,
        installer_asset: _VerifiedAsset,
        build_info_bytes: bytes,
        license_inventory_bytes: bytes,
    ) -> None:
        self.portable_asset = portable_asset
        self.installer_asset = installer_asset
        self.build_info_bytes = build_info_bytes
        self.license_inventory_bytes = license_inventory_bytes


def sha256(path: Path) -> str:
    """Compute the lowercase SHA-256 hex digest of a regular file."""
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def sha256_bytes(data: bytes) -> str:
    """Compute the lowercase SHA-256 hex digest of an in-memory buffer."""
    return hashlib.sha256(data).hexdigest()


def _read_json_object(path: Path) -> dict[str, Any]:
    value = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(value, dict):
        raise ValueError(f"invalid JSON object: {path.name}")
    return value


def _ensure_regular_file(path: Path, root: Path) -> None:
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"expected regular non-symlink file: {path}")
    resolved_root = root.resolve()
    rel = path.relative_to(root)
    cursor = root
    for part in rel.parts:
        cursor = cursor / part
        if cursor.is_symlink():
            raise ValueError(f"symlink component not allowed: {cursor}")
    if not path.resolve().is_relative_to(resolved_root):
        raise ValueError(f"path escapes root directory: {path}")


def _single(root: Path, pattern: str) -> Path:
    files = sorted(root.glob(pattern))
    if len(files) != 1 or not files[0].is_file() or files[0].is_symlink():
        raise ValueError(f"expected exactly one regular {pattern} in {root}")
    return files[0]


def _verify_checksums(root: Path) -> set[str]:
    """Validate every SHA256SUMS.txt entry without resolving outside its root."""
    if not root.is_dir() or root.is_symlink():
        raise ValueError(f"incoming artifact directory is missing or unsafe: {root}")
    sums_path = root / "SHA256SUMS.txt"
    _ensure_regular_file(sums_path, root)
    seen: set[str] = set()
    seen_casefold: set[str] = set()
    for line in sums_path.read_text(encoding="utf-8").splitlines():
        match = re.fullmatch(r"([0-9a-f]{64})  (.+)", line)
        if match is None:
            raise ValueError(f"invalid checksum manifest line in {sums_path}")
        digest, raw_name = match.groups()
        relative = safe_archive_path(root, raw_name)
        normalized = str(relative)
        key = normalized.casefold()
        if normalized in seen or key in seen_casefold:
            raise ValueError(f"duplicate checksum entry: {raw_name}")
        target = root / relative
        _ensure_regular_file(target, root)
        if sha256(target) != digest:
            raise ValueError(f"producer checksum mismatch: {raw_name}")
        seen.add(normalized)
        seen_casefold.add(key)
    if not seen:
        raise ValueError(f"empty checksum manifest: {sums_path}")
    return seen


def _check_forbidden_member(artifact: Path, path: PurePosixPath) -> None:
    parts = tuple(part.casefold() for part in path.parts)
    if (
        _FORBIDDEN_PARTS.intersection(parts)
        or path.name.casefold() in _FORBIDDEN_NAMES
        or path.suffix.casefold() in _FORBIDDEN_SUFFIXES
    ):
        raise ValueError(f"forbidden artifact member {path} in {artifact.name}")


def _normalize_tar_member_name(artifact: Path, raw_name: str, *, is_dir: bool) -> PurePosixPath | None:
    if is_dir and raw_name in (".", "./"):
        return None
    if not raw_name or any(ord(ch) < 32 or ord(ch) == 127 for ch in raw_name):
        raise ValueError(f"unsafe archive path in {artifact.name}")
    trimmed = raw_name
    while trimmed.startswith("./"):
        trimmed = trimmed[2:]
    if not is_dir and trimmed.endswith("/"):
        raise ValueError(f"non-directory tar member ends with '/': {raw_name}")
    if is_dir:
        trimmed = trimmed.rstrip("/")
    path = safe_archive_path(artifact, trimmed)
    _check_forbidden_member(artifact, path)
    return path


def _inspect_zip(archive_path: Path) -> dict[str, bytes]:
    """Read and validate all ZIP regular files without extracting to disk."""
    files: dict[str, bytes] = {}
    seen_casefold: set[str] = set()
    total_unpacked = 0
    with zipfile.ZipFile(archive_path) as archive:
        bad_member = archive.testzip()
        if bad_member is not None:
            raise ValueError(f"ZIP CRC failure on {bad_member} in {archive_path.name}")
        for entry in archive.infolist():
            mode = (entry.external_attr >> 16) & 0o170000
            if mode == 0o120000:
                raise ValueError(f"ZIP contains symbolic link: {entry.filename} in {archive_path.name}")
            is_dir = entry.is_dir()
            raw_name = entry.filename
            if not is_dir and raw_name.endswith("/"):
                raise ValueError(f"non-directory ZIP entry ends with '/': {raw_name}")
            path = safe_archive_path(archive_path, raw_name)
            _check_forbidden_member(archive_path, path)
            normalized = str(path)
            key = normalized.casefold()
            if key in seen_casefold:
                raise ValueError(f"duplicate ZIP archive path: {raw_name} in {archive_path.name}")
            seen_casefold.add(key)
            if is_dir:
                continue
            total_unpacked += entry.file_size
            if total_unpacked > MAX_UNPACKED_ARCHIVE_BYTES:
                raise ValueError(f"unpacked ZIP size exceeds safety ceiling in {archive_path.name}")
            data = archive.read(entry)
            if len(data) != entry.file_size:
                raise ValueError(f"ZIP entry size mismatch: {raw_name}")
            files[normalized] = data
    return files


def _inspect_tar_gz(
    archive_path: Path,
    *,
    allowed_symlinks: dict[str, str] | None = None,
) -> tuple[dict[str, bytes], dict[str, str]]:
    """Read and validate a .tar.gz archive without extracting to disk."""
    files: dict[str, bytes] = {}
    symlinks: dict[str, str] = {}
    seen_casefold: set[str] = set()
    total_unpacked = 0
    allowed = allowed_symlinks or {}
    with tarfile.open(archive_path, "r:gz") as archive:
        for entry in archive.getmembers():
            is_dir = entry.isdir()
            path = _normalize_tar_member_name(archive_path, entry.name, is_dir=is_dir)
            if path is None:
                continue
            normalized = str(path)
            key = normalized.casefold()
            if key in seen_casefold:
                raise ValueError(f"duplicate tar archive path: {entry.name} in {archive_path.name}")
            seen_casefold.add(key)
            if is_dir:
                continue
            if entry.issym():
                expected_target = allowed.get(normalized)
                if expected_target is None or entry.linkname != expected_target:
                    raise ValueError(
                        f"unexpected symbolic link {normalized} -> {entry.linkname} in {archive_path.name}"
                    )
                symlinks[normalized] = entry.linkname
                continue
            if not entry.isfile():
                raise ValueError(f"tar archive contains unsupported special entry {entry.name} in {archive_path.name}")
            total_unpacked += entry.size
            if total_unpacked > MAX_UNPACKED_ARCHIVE_BYTES:
                raise ValueError(f"unpacked tar size exceeds safety ceiling in {archive_path.name}")
            handle = archive.extractfile(entry)
            if handle is None:
                raise ValueError(f"unreadable tar file entry: {entry.name}")
            with handle:
                data = handle.read()
            if len(data) != entry.size:
                raise ValueError(f"tar entry size mismatch: {entry.name}")
            files[normalized] = data
    return files, symlinks


def _verify_embedded_checksums(
    archive_path: Path,
    files: dict[str, bytes],
    required_paths: set[str],
) -> None:
    if "SHA256SUMS.txt" not in files:
        raise ValueError(f"missing internal SHA256SUMS.txt in {archive_path.name}")
    seen: set[str] = set()
    for line in files["SHA256SUMS.txt"].decode("utf-8").splitlines():
        match = re.fullmatch(r"([0-9a-f]{64})  (.+)", line)
        if match is None:
            raise ValueError(f"invalid internal SHA256SUMS.txt line in {archive_path.name}")
        digest, raw_name = match.groups()
        normalized = str(safe_archive_path(archive_path, raw_name))
        if normalized in seen or normalized not in files:
            raise ValueError(f"duplicate or missing internal SHA256SUMS.txt target {raw_name} in {archive_path.name}")
        if sha256_bytes(files[normalized]) != digest:
            raise ValueError(f"internal checksum mismatch for {raw_name} in {archive_path.name}")
        seen.add(normalized)
    if not seen or not required_paths <= seen:
        missing = sorted(required_paths - seen)
        raise ValueError(f"internal SHA256SUMS.txt in {archive_path.name} omits: {', '.join(missing)}")


def _lookup_ocr_manifest_digest(
    manifest: dict[str, Any],
    files_map: dict[str, Any] | None,
    keys: tuple[str, ...],
) -> str | None:
    for source in (manifest, files_map):
        if source is None:
            continue
        for key in keys:
            if key not in source:
                continue
            entry = source[key]
            if isinstance(entry, str):
                digest = entry
            elif isinstance(entry, dict) and isinstance(entry.get("sha256"), str):
                digest = entry["sha256"]
            else:
                raise ValueError(f"invalid ocr-manifest.json entry for {key}")
            if not _SHA256_CASE_RE.fullmatch(digest):
                raise ValueError(f"invalid SHA-256 digest in ocr-manifest.json for {key}")
            return digest.lower()
    return None


def _verify_ocr_bundle(label: str, files: dict[str, bytes], ocr_prefix: str) -> None:
    for name in REQUIRED_OCR_FILES:
        key = f"{ocr_prefix}/{name}"
        data = files.get(key)
        if not data:
            raise ValueError(f"{label} missing or empty OCR asset: {key}")

    try:
        json.loads(files[f"{ocr_prefix}/charset.json"].decode("utf-8"))
        manifest = json.loads(files[f"{ocr_prefix}/ocr-manifest.json"].decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise ValueError(f"{label} contains malformed OCR JSON asset") from exc
    if not isinstance(manifest, dict):
        raise ValueError(f"{label} ocr-manifest.json must be a JSON object")

    files_map = manifest.get("files")
    if files_map is not None and not isinstance(files_map, dict):
        raise ValueError(f"{label} ocr-manifest.json 'files' must be an object")

    model_digest = _lookup_ocr_manifest_digest(manifest, files_map, ("common_old.onnx", "model", "model_sha256"))
    charset_digest = _lookup_ocr_manifest_digest(manifest, files_map, ("charset.json", "charset", "charset_sha256"))
    if model_digest is None or charset_digest is None:
        raise ValueError(f"{label} ocr-manifest.json must declare digests for common_old.onnx and charset.json")
    if sha256_bytes(files[f"{ocr_prefix}/common_old.onnx"]) != model_digest:
        raise ValueError(f"{label} common_old.onnx digest disagrees with ocr-manifest.json")
    if sha256_bytes(files[f"{ocr_prefix}/charset.json"]) != charset_digest:
        raise ValueError(f"{label} charset.json digest disagrees with ocr-manifest.json")


def _extract_inventory_file_entries(
    raw_files: Any,
    *,
    label: str,
    require_dict_format: bool = False,
) -> list[tuple[str, str]]:
    entries: list[tuple[str, str]] = []
    if isinstance(raw_files, dict):
        for rel_path, digest in raw_files.items():
            if not isinstance(rel_path, str) or not isinstance(digest, str) or not _SHA256_RE.fullmatch(digest):
                raise ValueError(f"{label} LICENSE-INVENTORY.json has invalid dict file entry")
            entries.append((rel_path, digest))
    elif isinstance(raw_files, list) and not require_dict_format:
        for item in raw_files:
            if not isinstance(item, dict):
                raise ValueError(f"{label} LICENSE-INVENTORY.json has invalid file entry")
            rel_path, digest = item.get("path"), item.get("sha256")
            if not isinstance(rel_path, str) or not isinstance(digest, str) or not _SHA256_RE.fullmatch(digest):
                raise ValueError(f"{label} LICENSE-INVENTORY.json has invalid file path or sha256")
            entries.append((rel_path, digest))
    else:
        raise ValueError(f"{label} LICENSE-INVENTORY.json component files must be non-empty")
    if not entries:
        raise ValueError(f"{label} LICENSE-INVENTORY.json component has no license files")
    return entries


def _verify_list_license_inventory(
    inventory_bytes: bytes,
    *,
    require_ocr_components: bool,
    label: str,
) -> list[tuple[str, str]]:
    inventory = json.loads(inventory_bytes.decode("utf-8"))
    if (
        not isinstance(inventory, dict)
        or inventory.get("schema_version") != 1
        or inventory.get("missing") != []
        or not isinstance(inventory.get("components"), list)
        or not inventory["components"]
    ):
        raise ValueError(f"{label} LICENSE-INVENTORY.json is missing or incomplete")
    component_names: set[str] = set()
    entries: list[tuple[str, str]] = []
    for component in inventory["components"]:
        if not isinstance(component, dict) or not isinstance(component.get("name"), str) or not component["name"]:
            raise ValueError(f"{label} LICENSE-INVENTORY.json contains an unnamed component")
        component_names.add(component["name"])
        entries.extend(_extract_inventory_file_entries(component.get("files"), label=label))
    if require_ocr_components and not REQUIRED_OCR_COMPONENTS <= component_names:
        missing = sorted(REQUIRED_OCR_COMPONENTS - component_names)
        raise ValueError(f"{label} LICENSE-INVENTORY.json missing required OCR components: {', '.join(missing)}")
    return entries


def _verify_linux_license_inventory(
    inventory_bytes: bytes,
    *,
    require_ocr_components: bool,
    label: str,
) -> list[tuple[str, str]]:
    inventory = json.loads(inventory_bytes.decode("utf-8"))
    if isinstance(inventory, list):
        components = inventory
    elif (
        isinstance(inventory, dict)
        and inventory.get("schema_version") == 1
        and inventory.get("missing") == []
        and isinstance(inventory.get("components"), list)
    ):
        components = inventory["components"]
    else:
        raise ValueError(f"{label} LICENSE-INVENTORY.json is malformed")
    if not components:
        raise ValueError(f"{label} LICENSE-INVENTORY.json contains no components")
    component_names: set[str] = set()
    entries: list[tuple[str, str]] = []
    for component in components:
        if not isinstance(component, dict) or not isinstance(component.get("name"), str) or not component["name"]:
            raise ValueError(f"{label} LICENSE-INVENTORY.json contains an unnamed component")
        component_names.add(component["name"])
        entries.extend(_extract_inventory_file_entries(component.get("files"), label=label, require_dict_format=True))
    if require_ocr_components and not REQUIRED_OCR_COMPONENTS <= component_names:
        missing = sorted(REQUIRED_OCR_COMPONENTS - component_names)
        raise ValueError(f"{label} LICENSE-INVENTORY.json missing required OCR components: {', '.join(missing)}")
    return entries


def _verify_inventory_hashes(
    archive_path: Path,
    files: dict[str, bytes],
    entries: list[tuple[str, str]],
    *,
    prefix: str = "",
) -> None:
    for rel_path, expected_digest in entries:
        safe_rel = str(safe_archive_path(archive_path, rel_path))
        archive_key = f"{prefix}{safe_rel}"
        data = files.get(archive_key)
        if data is None:
            raise ValueError(f"missing bundled license file {archive_key} in {archive_path.name}")
        if sha256_bytes(data) != expected_digest:
            raise ValueError(f"bundled license digest mismatch for {archive_key} in {archive_path.name}")


def _parse_glibc_version(raw: object, label: str) -> tuple[int, ...]:
    if not isinstance(raw, str) or not re.fullmatch(r"\d+(?:\.\d+)+", raw):
        raise ValueError(f"{label} has invalid maximum_glibc: {raw!r}")
    parts = [int(part) for part in raw.split(".")]
    while len(parts) > 2 and parts[-1] == 0:
        parts.pop()
    parsed = tuple(parts)
    if parsed > MAX_GLIBC_VERSION:
        raise ValueError(f"{label} exceeds GLIBC_2.28 ceiling: GLIBC_{raw}")
    return parsed


def _verify_windows(
    windows_dir: Path,
    version: str,
    commit: str,
    repository_license_bytes: bytes,
) -> _VerifiedWindows:
    checksums = _verify_checksums(windows_dir)
    portable = _single(windows_dir, f"SWUCheckin-{version}-win-x64-Portable.zip")
    installer = _single(windows_dir, f"SWUCheckin-{version}-win-x64-Setup.exe")
    if not {portable.name, installer.name, "BUILD-INFO.json", "LICENSE-INVENTORY.json"} <= checksums:
        raise ValueError("Windows SHA256SUMS.txt does not cover all required release inputs")

    sidecar_sha = windows_dir / f"{portable.name}.sha256"
    if sidecar_sha.exists():
        _ensure_regular_file(sidecar_sha, windows_dir)
        expected_line = f"{sha256(portable)}  {portable.name}"
        if sidecar_sha.read_text(encoding="utf-8").strip() != expected_line:
            raise ValueError(f"Windows Portable ZIP sidecar checksum mismatch: {sidecar_sha.name}")

    if portable.stat().st_size > MAX_WINDOWS_PORTABLE_BYTES:
        raise ValueError(
            f"Windows Portable ZIP ({portable.stat().st_size} bytes) exceeds 35 MiB budget ({MAX_WINDOWS_PORTABLE_BYTES})"
        )

    with installer.open("rb") as handle:
        if handle.read(2) != b"MZ":
            raise ValueError("Windows installer is not a PE executable")

    build_info_path = windows_dir / "BUILD-INFO.json"
    inventory_path = windows_dir / "LICENSE-INVENTORY.json"
    _ensure_regular_file(build_info_path, windows_dir)
    _ensure_regular_file(inventory_path, windows_dir)
    build_info_bytes = build_info_path.read_bytes()
    inventory_bytes = inventory_path.read_bytes()

    info = _read_json_object(build_info_path)
    if (
        info.get("application_version") != version
        or info.get("source_commit") != commit
        or info.get("source_dirty") is not False
        or info.get("signature") != "unsigned"
        or info.get("ocr_bundled") is not True
    ):
        raise ValueError("Windows BUILD-INFO.json provenance mismatch")
    if "architecture" in info and info["architecture"] not in {"AMD64", "x86_64"}:
        raise ValueError("Windows BUILD-INFO.json architecture mismatch")

    inv_entries = _verify_list_license_inventory(inventory_bytes, require_ocr_components=True, label="windows-x64")

    zip_files = _inspect_zip(portable)
    if zip_files.get("SWUCheckin/BUILD-INFO.json") != build_info_bytes:
        raise ValueError("Windows Portable ZIP BUILD-INFO.json differs from outer BUILD-INFO.json")
    if zip_files.get("SWUCheckin/LICENSE-INVENTORY.json") != inventory_bytes:
        raise ValueError("Windows Portable ZIP LICENSE-INVENTORY.json differs from outer LICENSE-INVENTORY.json")
    if zip_files.get("SWUCheckin/LICENSE") != repository_license_bytes:
        raise ValueError("Windows Portable ZIP LICENSE differs from repository LICENSE")

    for required in ("SWUCheckin/SWUCheckin.exe", "SWUCheckin/swu-checkin.exe", "SWUCheckin/onnxruntime.dll"):
        if not zip_files.get(required):
            raise ValueError(f"Windows Portable ZIP missing required binary/runtime: {required}")

    _verify_ocr_bundle("windows-x64", zip_files, "SWUCheckin/ocr")
    _verify_inventory_hashes(portable, zip_files, inv_entries, prefix="SWUCheckin/build-info/")

    return _VerifiedWindows(
        portable_asset=_VerifiedAsset(portable, "windows-x64", "portable", True, info),
        installer_asset=_VerifiedAsset(installer, "windows-x64", "installer", True, info),
        build_info_bytes=build_info_bytes,
        license_inventory_bytes=inventory_bytes,
    )


def _verify_macos(
    root: Path,
    arch: str,
    version: str,
    commit: str,
    repository_license_bytes: bytes,
) -> _VerifiedMacOS:
    label = f"macos-{arch}"
    checksums = _verify_checksums(root)
    app_zip = _single(root, f"SWUCheckin-{version}-macos15-{arch}-preview.zip")
    cli_tar = _single(root, f"swu-checkin-{version}-macos15-{arch}.tar.gz")
    if not {app_zip.name, cli_tar.name, "BUILD-INFO.json", "LICENSE-INVENTORY.json"} <= checksums:
        raise ValueError(f"{label} SHA256SUMS.txt does not cover all required release inputs")

    if app_zip.stat().st_size > MAX_MACOS_APP_BYTES:
        raise ValueError(
            f"{label} preview .app ZIP ({app_zip.stat().st_size} bytes) exceeds 35 MiB budget ({MAX_MACOS_APP_BYTES})"
        )
    if cli_tar.stat().st_size > MAX_MACOS_CLI_BYTES:
        raise ValueError(
            f"{label} standalone CLI tarball ({cli_tar.stat().st_size} bytes) exceeds 6 MiB budget ({MAX_MACOS_CLI_BYTES})"
        )

    build_info_path = root / "BUILD-INFO.json"
    inventory_path = root / "LICENSE-INVENTORY.json"
    _ensure_regular_file(build_info_path, root)
    _ensure_regular_file(inventory_path, root)
    build_info_bytes = build_info_path.read_bytes()
    inventory_bytes = inventory_path.read_bytes()

    info = _read_json_object(build_info_path)
    if (
        info.get("application_version") != version
        or info.get("source_commit") != commit
        or info.get("source_dirty") is not False
        or info.get("architecture") != arch
        or info.get("signature") != "ad-hoc; no Developer ID"
        or info.get("notarized") is not False
        or info.get("ocr_bundled") is not True
    ):
        raise ValueError(f"{label} BUILD-INFO.json provenance mismatch")

    inv_entries = _verify_list_license_inventory(inventory_bytes, require_ocr_components=True, label=label)

    app_files = _inspect_zip(app_zip)
    app_info_prefix = "SWUCheckin.app/Contents/Resources/build-info/"
    if app_files.get(app_info_prefix + "BUILD-INFO.json") != build_info_bytes:
        raise ValueError(f"{label} preview .app BUILD-INFO.json differs from outer BUILD-INFO.json")
    if app_files.get(app_info_prefix + "LICENSE-INVENTORY.json") != inventory_bytes:
        raise ValueError(f"{label} preview .app LICENSE-INVENTORY.json differs from outer LICENSE-INVENTORY.json")
    if app_files.get("SWUCheckin.app/Contents/Resources/LICENSE") != repository_license_bytes:
        raise ValueError(f"{label} preview .app LICENSE differs from repository LICENSE")

    for required in (
        "SWUCheckin.app/Contents/MacOS/SWUCheckin",
        "SWUCheckin.app/Contents/MacOS/swu-checkin",
        "SWUCheckin.app/Contents/Frameworks/libonnxruntime.dylib",
    ):
        if not app_files.get(required):
            raise ValueError(f"{label} preview .app missing required binary/runtime: {required}")

    _verify_ocr_bundle(label, app_files, "SWUCheckin.app/Contents/Resources/ocr")
    _verify_inventory_hashes(app_zip, app_files, inv_entries, prefix=app_info_prefix)

    cli_files, _ = _inspect_tar_gz(cli_tar, allowed_symlinks=None)
    if not cli_files.get("bin/swu-checkin"):
        raise ValueError(f"{label} standalone CLI tarball missing bin/swu-checkin")
    if cli_files.get("LICENSE") != repository_license_bytes:
        raise ValueError(f"{label} standalone CLI tarball LICENSE differs from repository LICENSE")
    if "BUILD-INFO.json" not in cli_files or "LICENSE-INVENTORY.json" not in cli_files:
        raise ValueError(f"{label} standalone CLI tarball missing BUILD-INFO.json or LICENSE-INVENTORY.json")

    cli_info = json.loads(cli_files["BUILD-INFO.json"].decode("utf-8"))
    if (
        not isinstance(cli_info, dict)
        or (cli_info.get("application_version") or cli_info.get("version")) != version
        or (cli_info.get("source_commit") or cli_info.get("commit")) != commit
        or cli_info.get("source_dirty") is not False
        or (cli_info.get("architecture") or cli_info.get("arch")) != arch
    ):
        raise ValueError(f"{label} standalone CLI tarball BUILD-INFO.json provenance mismatch")

    _verify_embedded_checksums(
        cli_tar,
        cli_files,
        {"bin/swu-checkin", "LICENSE", "BUILD-INFO.json", "LICENSE-INVENTORY.json"},
    )
    cli_inv_entries = _verify_list_license_inventory(
        cli_files["LICENSE-INVENTORY.json"], require_ocr_components=False, label=f"{label}-cli"
    )
    _verify_inventory_hashes(cli_tar, cli_files, cli_inv_entries, prefix="")

    return _VerifiedMacOS(
        app_asset=_VerifiedAsset(app_zip, label, "preview-app", True, info),
        cli_asset=_VerifiedAsset(cli_tar, label, "cli", bool(cli_info.get("ocr_bundled", False)), cli_info),
        arch=arch,
        build_info_bytes=build_info_bytes,
        license_inventory_bytes=inventory_bytes,
    )


def _verify_linux(
    root: Path,
    arch: str,
    with_ocr: bool,
    version: str,
    commit: str,
    repository_license_bytes: bytes,
) -> _VerifiedLinux:
    ocr_tag = "with-ocr" if with_ocr else "no-ocr"
    tag_key = f"linux-{arch}-{ocr_tag}"
    label_prefix = f"LINUX-{arch.upper()}-{'WITH-OCR' if with_ocr else 'NO-OCR'}"
    budget_bytes = MAX_LINUX_WITH_OCR_BYTES if with_ocr else MAX_LINUX_NO_OCR_BYTES

    checksums = _verify_checksums(root)
    archive = _single(root, f"swu-checkin-{version}-linux-{arch}-{ocr_tag}.tar.gz")
    if archive.name not in checksums:
        raise ValueError(f"{tag_key} SHA256SUMS.txt does not cover {archive.name}")

    archive_size = archive.stat().st_size
    if archive_size > budget_bytes:
        raise ValueError(f"{tag_key} archive ({archive_size} bytes) exceeds budget ({budget_bytes} bytes)")
    archive_digest = sha256(archive)

    metrics_path = root / "METRICS.json"
    _ensure_regular_file(metrics_path, root)
    metrics = _read_json_object(metrics_path)
    expected_target = _LINUX_TARGETS[arch]
    if (
        metrics.get("arch") != arch
        or metrics.get("archive") != archive.name
        or metrics.get("archive_bytes") != archive_size
        or metrics.get("archive_sha256") != archive_digest
        or metrics.get("commit") != commit
        or metrics.get("version") != version
        or metrics.get("ocr") is not with_ocr
        or metrics.get("within_budget") is not True
    ):
        raise ValueError(f"{tag_key} METRICS.json provenance or integrity mismatch")
    if "target" in metrics and metrics["target"] != expected_target:
        raise ValueError(f"{tag_key} METRICS.json target mismatch")
    if "budget_bytes" in metrics and metrics["budget_bytes"] != budget_bytes:
        raise ValueError(f"{tag_key} METRICS.json budget_bytes mismatch")
    metrics_glibc = _parse_glibc_version(metrics.get("maximum_glibc"), f"{tag_key} METRICS.json")

    tar_files, tar_symlinks = _inspect_tar_gz(archive, allowed_symlinks={"bin/swu-checkin-notify": "swu-checkin"})
    if not tar_files.get("bin/swu-checkin"):
        raise ValueError(f"{tag_key} tarball missing bin/swu-checkin")
    if tar_symlinks.get("bin/swu-checkin-notify") != "swu-checkin":
        raise ValueError(f"{tag_key} tarball missing bin/swu-checkin-notify -> swu-checkin symlink")
    if tar_files.get("LICENSE") != repository_license_bytes:
        raise ValueError(f"{tag_key} tarball LICENSE differs from repository LICENSE")
    if "BUILD-INFO.json" not in tar_files or "LICENSE-INVENTORY.json" not in tar_files:
        raise ValueError(f"{tag_key} tarball missing BUILD-INFO.json or LICENSE-INVENTORY.json")

    build_info_bytes = tar_files["BUILD-INFO.json"]
    inventory_bytes = tar_files["LICENSE-INVENTORY.json"]
    build_info = json.loads(build_info_bytes.decode("utf-8"))
    if (
        not isinstance(build_info, dict)
        or build_info.get("arch") != arch
        or build_info.get("commit") != commit
        or build_info.get("version") != version
        or build_info.get("ocr") is not with_ocr
    ):
        raise ValueError(f"{tag_key} tarball BUILD-INFO.json provenance mismatch")
    if "target" in build_info and build_info["target"] != expected_target:
        raise ValueError(f"{tag_key} tarball BUILD-INFO.json target mismatch")
    info_glibc = _parse_glibc_version(build_info.get("maximum_glibc"), f"{tag_key} BUILD-INFO.json")
    if info_glibc != metrics_glibc:
        raise ValueError(f"{tag_key} BUILD-INFO.json and METRICS.json maximum_glibc disagree")

    required_internal = {"bin/swu-checkin", "LICENSE", "BUILD-INFO.json", "LICENSE-INVENTORY.json"}
    if with_ocr:
        if not tar_files.get("lib/libonnxruntime.so"):
            raise ValueError(f"{tag_key} tarball missing lib/libonnxruntime.so")
        _verify_ocr_bundle(tag_key, tar_files, "ocr")
        required_internal.update(
            {
                "lib/libonnxruntime.so",
                "ocr/common_old.onnx",
                "ocr/charset.json",
                "ocr/ocr-manifest.json",
            }
        )
    else:
        if any(name == "lib/libonnxruntime.so" or name.startswith("ocr/") for name in tar_files):
            raise ValueError(f"{tag_key} zero-OCR tarball unexpectedly contains OCR/ORT assets")

    _verify_embedded_checksums(archive, tar_files, required_internal)
    inv_entries = _verify_linux_license_inventory(inventory_bytes, require_ocr_components=with_ocr, label=tag_key)
    _verify_inventory_hashes(archive, tar_files, inv_entries, prefix="")

    return _VerifiedLinux(
        asset=_VerifiedAsset(archive, f"linux-{arch}", f"cli-{ocr_tag}", with_ocr, build_info),
        tag_key=tag_key,
        label_prefix=label_prefix,
        metrics=metrics,
        build_info_bytes=build_info_bytes,
        license_inventory_bytes=inventory_bytes,
        budget_bytes=budget_bytes,
    )


def stage_rust_assets(
    *,
    linux_x64_no_ocr: Path,
    linux_arm64_no_ocr: Path,
    linux_x64_with_ocr: Path,
    linux_arm64_with_ocr: Path,
    windows_dir: Path,
    macos_arm64_dir: Path,
    macos_x86_64_dir: Path,
    version: str,
    commit: str,
    output: Path,
    repository_license: Path,
    notes: Path | None = None,
) -> dict[str, Any]:
    """Verify all Rust release preflight inputs before writing any output files."""
    if not re.fullmatch(r"\d+\.\d+\.\d+", version) or not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("an exact numeric major.minor.patch version and 40-hex commit are required")
    if output.is_symlink() or (output.exists() and (not output.is_dir() or any(output.iterdir()))):
        raise ValueError(f"refusing to overwrite an existing non-empty staged directory: {output}")
    if repository_license.is_symlink() or not repository_license.is_file():
        raise ValueError(f"repository LICENSE file is missing or unsafe: {repository_license}")
    repository_license_bytes = repository_license.read_bytes()
    if not repository_license_bytes:
        raise ValueError("repository LICENSE file is empty")
    notes_bytes: bytes | None = None
    if notes is not None:
        if notes.is_symlink() or not notes.is_file():
            raise ValueError(f"release notes file is missing or unsafe: {notes}")
        notes_bytes = notes.read_bytes()
        if not notes_bytes:
            raise ValueError("release notes file is empty")

    # Validate every incoming directory completely before creating `output`.
    verified_windows = _verify_windows(windows_dir, version, commit, repository_license_bytes)
    verified_macos = [
        _verify_macos(macos_arm64_dir, "arm64", version, commit, repository_license_bytes),
        _verify_macos(macos_x86_64_dir, "x86_64", version, commit, repository_license_bytes),
    ]
    verified_linux = [
        _verify_linux(linux_x64_no_ocr, "x86_64", False, version, commit, repository_license_bytes),
        _verify_linux(linux_arm64_no_ocr, "aarch64", False, version, commit, repository_license_bytes),
        _verify_linux(linux_x64_with_ocr, "x86_64", True, version, commit, repository_license_bytes),
        _verify_linux(linux_arm64_with_ocr, "aarch64", True, version, commit, repository_license_bytes),
    ]

    deliverables: list[_VerifiedAsset] = [
        verified_windows.portable_asset,
        verified_windows.installer_asset,
        *(entry.app_asset for entry in verified_macos),
        *(entry.cli_asset for entry in verified_macos),
        *(entry.asset for entry in verified_linux),
    ]

    output.mkdir(parents=True, exist_ok=True)
    staged_assets: list[dict[str, Any]] = []
    for item in deliverables:
        target = output / item.source.name
        shutil.copyfile(item.source, target)
        staged_assets.append(
            {
                "name": target.name,
                "sha256": sha256(target),
                "size": target.stat().st_size,
                "platform": item.platform,
                "kind": item.kind,
                "ocr_bundled": item.ocr_bundled,
                "version": version,
                "source_commit": commit,
                "provenance": item.provenance,
            }
        )

    (output / "LICENSE").write_bytes(repository_license_bytes)
    if notes_bytes is not None:
        (output / "RELEASE-NOTES.md").write_bytes(notes_bytes)
    (output / "WINDOWS-BUILD-INFO.json").write_bytes(verified_windows.build_info_bytes)
    (output / "WINDOWS-LICENSE-INVENTORY.json").write_bytes(verified_windows.license_inventory_bytes)

    for mac_item in verified_macos:
        prefix = f"MACOS-{mac_item.arch.upper()}"
        (output / f"{prefix}-BUILD-INFO.json").write_bytes(mac_item.build_info_bytes)
        (output / f"{prefix}-LICENSE-INVENTORY.json").write_bytes(mac_item.license_inventory_bytes)

    for linux_item in verified_linux:
        (output / f"{linux_item.label_prefix}-BUILD-INFO.json").write_bytes(linux_item.build_info_bytes)
        (output / f"{linux_item.label_prefix}-LICENSE-INVENTORY.json").write_bytes(linux_item.license_inventory_bytes)

    budgets: dict[str, dict[str, Any]] = {
        "windows-x64-portable": {
            "bytes": verified_windows.portable_asset.source.stat().st_size,
            "limit_bytes": MAX_WINDOWS_PORTABLE_BYTES,
            "within_budget": True,
        }
    }
    for mac_item in verified_macos:
        budgets[f"macos-{mac_item.arch}-preview-app"] = {
            "bytes": mac_item.app_asset.source.stat().st_size,
            "limit_bytes": MAX_MACOS_APP_BYTES,
            "within_budget": True,
        }
        budgets[f"macos-{mac_item.arch}-cli"] = {
            "bytes": mac_item.cli_asset.source.stat().st_size,
            "limit_bytes": MAX_MACOS_CLI_BYTES,
            "within_budget": True,
        }
    for linux_item in verified_linux:
        budgets[linux_item.tag_key] = {
            "bytes": linux_item.asset.source.stat().st_size,
            "limit_bytes": linux_item.budget_bytes,
            "within_budget": True,
        }

    metrics_summary = {
        "schema_version": 1,
        "version": version,
        "source_commit": commit,
        "linux": {item.tag_key: item.metrics for item in verified_linux},
        "budgets": budgets,
    }
    (output / "RUST-METRICS-SUMMARY.json").write_text(
        json.dumps(metrics_summary, ensure_ascii=False, indent=2) + "\n",
        encoding="utf-8",
        newline="\n",
    )

    manifest = {
        "schema_version": 1,
        "version": version,
        "source_commit": commit,
        "developer": "MatchAll",
        "assets": staged_assets,
        "limitations": [
            "Windows is unsigned; macOS is ad-hoc signed and unnotarized",
            "macOS remains preview; physical Mac clean-user acceptance is incomplete",
            "Preflight staging only; never executes built binaries or publishes releases",
        ],
    }
    (output / "RUST-ASSET-MANIFEST.json").write_text(
        json.dumps(manifest, ensure_ascii=False, indent=2) + "\n",
        encoding="utf-8",
        newline="\n",
    )

    checksum_lines = [
        f"{sha256(path)}  {path.name}"
        for path in sorted(output.iterdir())
        if path.is_file() and path.name != "SHA256SUMS.txt"
    ]
    (output / "SHA256SUMS.txt").write_text("\n".join(checksum_lines) + "\n", encoding="utf-8", newline="\n")
    return manifest


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--linux-x64-no-ocr", type=Path, required=True)
    parser.add_argument("--linux-arm64-no-ocr", type=Path, required=True)
    parser.add_argument("--linux-x64-with-ocr", type=Path, required=True)
    parser.add_argument("--linux-arm64-with-ocr", type=Path, required=True)
    parser.add_argument("--windows-dir", type=Path, required=True)
    parser.add_argument("--macos-arm64-dir", type=Path, required=True)
    parser.add_argument("--macos-x86-64-dir", type=Path, required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--repository-license", type=Path, default=ROOT / "LICENSE")
    parser.add_argument("--notes", type=Path, default=None)
    args = parser.parse_args()

    manifest = stage_rust_assets(
        linux_x64_no_ocr=args.linux_x64_no_ocr,
        linux_arm64_no_ocr=args.linux_arm64_no_ocr,
        linux_x64_with_ocr=args.linux_x64_with_ocr,
        linux_arm64_with_ocr=args.linux_arm64_with_ocr,
        windows_dir=args.windows_dir,
        macos_arm64_dir=args.macos_arm64_dir,
        macos_x86_64_dir=args.macos_x86_64_dir,
        version=args.version,
        commit=args.commit,
        output=args.output,
        repository_license=args.repository_license,
        notes=args.notes,
    )
    print(
        json.dumps(
            {
                "version": manifest["version"],
                "source_commit": manifest["source_commit"],
                "assets": len(manifest["assets"]),
            }
        )
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
