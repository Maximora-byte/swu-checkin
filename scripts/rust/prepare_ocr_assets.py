"""Download, verify, and extract pinned OCR assets from the ddddocr wheel without executing wheel code."""

from __future__ import annotations

import argparse
import ast
import hashlib
import json
import os
import stat
import sys
import tempfile
import time
import urllib.error
import urllib.request
import zipfile
from pathlib import Path
from typing import Any

DEFAULT_MANIFEST = Path(__file__).resolve().parents[2] / "packaging/rust/ocr-manifest.json"
MAX_CHARSET_PY_BYTES = 4 * 1024 * 1024
MAX_DOWNLOAD_RETRIES = 3
TRANSIENT_HTTP_STATUS = frozenset({408, 429, 500, 502, 503, 504})
DOWNLOAD_CHUNK_BYTES = 64 * 1024
DOWNLOAD_TIMEOUT_SECONDS = 60


def _is_sha256_hex(value: Any) -> bool:
    return isinstance(value, str) and len(value) == 64 and all(ch in "0123456789abcdefABCDEF" for ch in value)


def _is_non_negative_int(value: Any) -> bool:
    return isinstance(value, int) and not isinstance(value, bool) and value >= 0


def _validate_safe_rel_path(raw_path: Any, label: str) -> str:
    if not isinstance(raw_path, str) or not raw_path or raw_path.startswith("/") or "\\" in raw_path:
        raise ValueError(f"invalid relative path for {label}: {raw_path!r}")
    parts = raw_path.split("/")
    if any(part in ("", ".", "..") for part in parts):
        raise ValueError(f"unsafe relative path for {label}: {raw_path!r}")
    return raw_path


def _validate_asset_spec(assets: dict[str, Any], name: str, *, require_charset_fields: bool = False) -> dict[str, Any]:
    spec = assets.get(name)
    if not isinstance(spec, dict):
        raise ValueError(f"manifest missing asset entry: {name}")
    _validate_safe_rel_path(spec.get("wheel_path"), f"assets.{name}.wheel_path")
    if not _is_non_negative_int(spec.get("bytes")):
        raise ValueError(f"manifest has invalid byte size for {name}")
    if not _is_sha256_hex(spec.get("sha256")):
        raise ValueError(f"manifest has invalid sha256 for {name}")
    if require_charset_fields:
        symbol = spec.get("symbol")
        if not isinstance(symbol, str) or not symbol:
            raise ValueError(f"manifest missing charset symbol for {name}")
        if not _is_non_negative_int(spec.get("entries")):
            raise ValueError(f"manifest has invalid entries count for {name}")
    return spec


def load_manifest(manifest_path: Path) -> dict[str, Any]:
    """Load and validate the pinned OCR asset manifest."""
    if manifest_path.is_symlink() or not manifest_path.is_file():
        raise ValueError(f"manifest file is missing or not a regular file: {manifest_path}")
    raw = json.loads(manifest_path.read_text(encoding="utf-8"))
    if not isinstance(raw, dict):
        raise ValueError("manifest root must be a JSON object")
    if raw.get("schema_version") != 1:
        raise ValueError(f"unsupported manifest schema_version: {raw.get('schema_version')!r}")
    if not isinstance(raw.get("package"), str) or not raw["package"]:
        raise ValueError("manifest missing package name")
    if not isinstance(raw.get("version"), str) or not raw["version"]:
        raise ValueError("manifest missing package version")

    wheel = raw.get("wheel")
    if not isinstance(wheel, dict):
        raise ValueError("manifest missing wheel object")
    filename = wheel.get("filename")
    if not isinstance(filename, str) or not filename or "/" in filename or "\\" in filename or filename in (".", ".."):
        raise ValueError(f"manifest has invalid wheel filename: {filename!r}")
    source = wheel.get("source")
    if not isinstance(source, str) or not source.startswith(("https://", "http://")):
        raise ValueError(f"manifest has invalid wheel source URL: {source!r}")
    if not _is_non_negative_int(wheel.get("bytes")):
        raise ValueError("manifest has invalid wheel byte size")
    if not _is_sha256_hex(wheel.get("sha256")):
        raise ValueError("manifest has invalid wheel sha256")

    assets = raw.get("assets")
    if not isinstance(assets, dict):
        raise ValueError("manifest missing assets object")
    _validate_asset_spec(assets, "common_old.onnx")
    _validate_asset_spec(assets, "charset.json", require_charset_fields=True)
    _validate_asset_spec(assets, "LICENSE")
    return raw


def _verify_open_stream(stream: Any, expected_bytes: int, expected_sha256: str, label: str) -> None:
    st = os.fstat(stream.fileno())
    if not stat.S_ISREG(st.st_mode):
        raise ValueError(f"{label} is not a regular file")
    if st.st_size != expected_bytes:
        raise ValueError(f"{label} byte size mismatch: {st.st_size} != {expected_bytes}")
    stream.seek(0)
    actual_sha256 = hashlib.file_digest(stream, "sha256").hexdigest()
    if actual_sha256 != expected_sha256.lower():
        raise ValueError(f"{label} sha256 mismatch: {actual_sha256} != {expected_sha256.lower()}")
    stream.seek(0)


def _verify_file(path: Path, expected_bytes: int, expected_sha256: str, label: str) -> None:
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"{label} is missing or not a regular file: {path}")
    with path.open("rb") as stream:
        _verify_open_stream(stream, expected_bytes, expected_sha256, label)


def _download_to_path(url: str, dest: Path, expected_bytes: int, expected_sha256: str) -> None:
    dest.parent.mkdir(parents=True, exist_ok=True)
    request = urllib.request.Request(url, headers={"User-Agent": "swu-checkin-ocr-assets/1.0"})
    for retry in range(MAX_DOWNLOAD_RETRIES + 1):
        fd, tmp_name = tempfile.mkstemp(prefix=f".{dest.name}.", suffix=".tmp", dir=dest.parent)
        tmp_path = Path(tmp_name)
        try:
            with os.fdopen(fd, "wb") as sink:
                with urllib.request.urlopen(request, timeout=DOWNLOAD_TIMEOUT_SECONDS) as response:
                    written = 0
                    while True:
                        chunk = response.read(DOWNLOAD_CHUNK_BYTES)
                        if not chunk:
                            break
                        written += len(chunk)
                        if written > expected_bytes:
                            raise ValueError(f"downloaded wheel exceeds expected size {expected_bytes} bytes")
                        sink.write(chunk)
            _verify_file(tmp_path, expected_bytes, expected_sha256, "downloaded wheel")
            os.replace(tmp_path, dest)
            return
        except urllib.error.HTTPError as exc:
            tmp_path.unlink(missing_ok=True)
            if exc.code in TRANSIENT_HTTP_STATUS and retry < MAX_DOWNLOAD_RETRIES:
                time.sleep(min(0.5 * (2**retry), 4.0))
                continue
            raise
        except (urllib.error.URLError, TimeoutError, OSError):
            tmp_path.unlink(missing_ok=True)
            if retry < MAX_DOWNLOAD_RETRIES:
                time.sleep(min(0.5 * (2**retry), 4.0))
                continue
            raise
        except Exception:
            tmp_path.unlink(missing_ok=True)
            raise


def _read_zip_member(archive: zipfile.ZipFile, member_path: str, max_bytes: int) -> bytes:
    matches = [info for info in archive.infolist() if info.filename == member_path]
    if len(matches) != 1:
        raise ValueError(f"expected exactly one archive member {member_path!r}, found {len(matches)}")
    info = matches[0]
    if info.is_dir():
        raise ValueError(f"archive member is a directory: {member_path!r}")
    if ((info.external_attr >> 16) & 0o170000) == 0o120000:
        raise ValueError(f"archive member cannot be a symlink: {member_path!r}")
    if info.file_size > max_bytes:
        raise ValueError(f"archive member {member_path!r} exceeds size limit ({info.file_size} > {max_bytes})")
    with archive.open(info, "r") as stream:
        data = stream.read(max_bytes + 1)
    if len(data) > max_bytes or len(data) != info.file_size:
        raise ValueError(f"archive member {member_path!r} size mismatch during extraction")
    return data


def _extract_charset_json(charsets_py_bytes: bytes, spec: dict[str, Any]) -> tuple[bytes, str]:
    source_text = charsets_py_bytes.decode("utf-8")
    tree = ast.parse(source_text, filename=spec["wheel_path"])
    symbol = spec["symbol"]

    matches: list[ast.AST] = []
    for node in tree.body:
        if isinstance(node, ast.Assign):
            if any(isinstance(target, ast.Name) and target.id == symbol for target in node.targets):
                matches.append(node.value)
        elif isinstance(node, ast.AnnAssign):
            if isinstance(node.target, ast.Name) and node.target.id == symbol and node.value is not None:
                matches.append(node.value)

    if len(matches) != 1:
        raise ValueError(f"expected exactly one top-level assignment for {symbol!r}, found {len(matches)}")

    value = ast.literal_eval(matches[0])
    if not isinstance(value, list):
        raise ValueError(f"{symbol!r} must evaluate to a list")
    if len(value) != spec["entries"]:
        raise ValueError(f"{symbol!r} entry count mismatch: {len(value)} != {spec['entries']}")
    if not all(isinstance(item, str) for item in value):
        raise ValueError(f"{symbol!r} must contain only strings")

    encoded = (json.dumps(value, ensure_ascii=False) + "\n").encode("utf-8")
    if len(encoded) != spec["bytes"]:
        raise ValueError(f"charset.json byte size mismatch: {len(encoded)} != {spec['bytes']}")
    digest = hashlib.sha256(encoded).hexdigest()
    if digest != spec["sha256"].lower():
        raise ValueError(f"charset.json sha256 mismatch: {digest} != {spec['sha256'].lower()}")
    return encoded, digest


def _verify_exact_asset(raw: bytes, spec: dict[str, Any], label: str) -> str:
    if len(raw) != spec["bytes"]:
        raise ValueError(f"{label} byte size mismatch: {len(raw)} != {spec['bytes']}")
    digest = hashlib.sha256(raw).hexdigest()
    if digest != spec["sha256"].lower():
        raise ValueError(f"{label} sha256 mismatch: {digest} != {spec['sha256'].lower()}")
    return digest


def _write_bytes_atomic(dest: Path, data: bytes) -> None:
    dest.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(prefix=f".{dest.name}.", suffix=".tmp", dir=dest.parent)
    tmp_path = Path(tmp_name)
    try:
        with os.fdopen(fd, "wb") as sink:
            sink.write(data)
        os.replace(tmp_path, dest)
    except Exception:
        tmp_path.unlink(missing_ok=True)
        raise


def _extract_and_verify_from_wheel(wheel_path: Path, manifest: dict[str, Any]) -> tuple[bytes, str, bytes, str, bytes]:
    wheel_spec = manifest["wheel"]
    if wheel_path.is_symlink() or not wheel_path.is_file():
        raise ValueError(f"wheel is missing or not a regular file: {wheel_path}")

    with wheel_path.open("rb") as stream:
        _verify_open_stream(stream, wheel_spec["bytes"], wheel_spec["sha256"], "wheel")
        with zipfile.ZipFile(stream, "r") as archive:
            assets = manifest["assets"]
            onnx_spec = assets["common_old.onnx"]
            onnx_bytes = _read_zip_member(archive, onnx_spec["wheel_path"], onnx_spec["bytes"])
            onnx_sha256 = _verify_exact_asset(onnx_bytes, onnx_spec, "common_old.onnx")

            charset_spec = assets["charset.json"]
            charsets_py_bytes = _read_zip_member(archive, charset_spec["wheel_path"], MAX_CHARSET_PY_BYTES)
            charset_bytes, charset_sha256 = _extract_charset_json(charsets_py_bytes, charset_spec)

            license_spec = assets["LICENSE"]
            license_bytes = _read_zip_member(archive, license_spec["wheel_path"], license_spec["bytes"])
            _verify_exact_asset(license_bytes, license_spec, "LICENSE")

    return onnx_bytes, onnx_sha256, charset_bytes, charset_sha256, license_bytes


def prepare_ocr_assets(
    *,
    manifest_path: Path = DEFAULT_MANIFEST,
    out_dir: Path,
    license_out: Path | None = None,
    wheel: Path | None = None,
    cache_dir: Path | None = None,
) -> dict[str, Any]:
    """Resolve, verify, and extract OCR model, charset, runtime manifest, and optional LICENSE."""
    manifest = load_manifest(manifest_path)
    wheel_spec = manifest["wheel"]

    if wheel is not None:
        onnx_bytes, onnx_sha256, charset_bytes, charset_sha256, license_bytes = _extract_and_verify_from_wheel(
            wheel, manifest
        )
    elif cache_dir is not None:
        cached_wheel = cache_dir / wheel_spec["filename"]
        if os.path.lexists(cached_wheel):
            _verify_file(cached_wheel, wheel_spec["bytes"], wheel_spec["sha256"], "cached wheel")
        else:
            _download_to_path(
                wheel_spec["source"],
                cached_wheel,
                wheel_spec["bytes"],
                wheel_spec["sha256"],
            )
        onnx_bytes, onnx_sha256, charset_bytes, charset_sha256, license_bytes = _extract_and_verify_from_wheel(
            cached_wheel, manifest
        )
    else:
        with tempfile.TemporaryDirectory() as tmp_dir:
            downloaded_wheel = Path(tmp_dir) / wheel_spec["filename"]
            _download_to_path(
                wheel_spec["source"],
                downloaded_wheel,
                wheel_spec["bytes"],
                wheel_spec["sha256"],
            )
            onnx_bytes, onnx_sha256, charset_bytes, charset_sha256, license_bytes = _extract_and_verify_from_wheel(
                downloaded_wheel, manifest
            )

    runtime_manifest = {
        "schema_version": 1,
        "source_package": manifest["package"],
        "source_version": manifest["version"],
        "files": {
            "common_old.onnx": {
                "bytes": len(onnx_bytes),
                "sha256": onnx_sha256,
            },
            "charset.json": {
                "bytes": len(charset_bytes),
                "sha256": charset_sha256,
            },
        },
    }
    runtime_manifest_bytes = (json.dumps(runtime_manifest, ensure_ascii=False, indent=2) + "\n").encode("utf-8")

    _write_bytes_atomic(out_dir / "common_old.onnx", onnx_bytes)
    _write_bytes_atomic(out_dir / "charset.json", charset_bytes)
    _write_bytes_atomic(out_dir / "ocr-manifest.json", runtime_manifest_bytes)
    if license_out is not None:
        _write_bytes_atomic(license_out, license_bytes)

    return runtime_manifest


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--manifest",
        type=Path,
        default=DEFAULT_MANIFEST,
        help="Path to pinned ocr-manifest.json",
    )
    parser.add_argument(
        "--out-dir",
        type=Path,
        required=True,
        help="Output directory for common_old.onnx, charset.json, and ocr-manifest.json",
    )
    parser.add_argument(
        "--license-out",
        type=Path,
        default=None,
        help="Optional output path for the verbatim upstream LICENSE file",
    )
    parser.add_argument(
        "--wheel",
        type=Path,
        default=None,
        help="Optional local ddddocr wheel path",
    )
    parser.add_argument(
        "--cache-dir",
        type=Path,
        default=None,
        help="Optional cache directory for the downloaded wheel",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    try:
        runtime_manifest = prepare_ocr_assets(
            manifest_path=args.manifest,
            out_dir=args.out_dir,
            license_out=args.license_out,
            wheel=args.wheel,
            cache_dir=args.cache_dir,
        )
    except (ValueError, OSError, urllib.error.URLError, zipfile.BadZipFile, SyntaxError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    print(json.dumps(runtime_manifest, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
