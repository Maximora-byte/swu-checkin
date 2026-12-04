"""Contract and pipeline tests for pinned ddddocr OCR assets preparation."""

from __future__ import annotations

import ast
import hashlib
import importlib.util
import io
import json
import subprocess
import sys
import tomllib
import urllib.error
import zipfile
from pathlib import Path
from typing import Any

import pytest

ROOT = Path(__file__).resolve().parents[1]
MANIFEST_PATH = ROOT / "packaging/rust/ocr-manifest.json"
SCRIPT_PATH = ROOT / "scripts/rust/prepare_ocr_assets.py"
UV_LOCK_PATH = ROOT / "uv.lock"


@pytest.fixture
def pipeline_mod():
    spec = importlib.util.spec_from_file_location("prepare_ocr_assets", SCRIPT_PATH)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _build_synthetic_fixture(
    base_dir: Path,
    *,
    onnx_bytes: bytes = b"synthetic-common-old-onnx-bytes",
    charset_py: str = 'CHARSET_OTHER = ["x"]\nCHARSET_OLD = ["", "A", "中", "7"]\n',
    charset_list: list[str] | None = None,
    license_bytes: bytes | None = b"MIT License\n\nSynthetic ddddocr license text.\n",
    wheel_sha256_override: str | None = None,
    onnx_sha256_override: str | None = None,
    charset_sha256_override: str | None = None,
    charset_entries_override: int | None = None,
) -> tuple[Path, Path, dict[str, Any]]:
    if charset_list is None:
        charset_list = ["", "A", "中", "7"]
    charset_json_bytes = (json.dumps(charset_list, ensure_ascii=False) + "\n").encode("utf-8")

    wheel_path = base_dir / "ddddocr-1.6.1-py3-none-any.whl"
    with zipfile.ZipFile(wheel_path, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("ddddocr/common_old.onnx", onnx_bytes)
        archive.writestr("ddddocr/charsets.py", charset_py.encode("utf-8"))
        if license_bytes is not None:
            archive.writestr("ddddocr-1.6.1.dist-info/licenses/LICENSE", license_bytes)

    wheel_bytes = wheel_path.read_bytes()
    manifest = {
        "schema_version": 1,
        "package": "ddddocr",
        "version": "1.6.1",
        "license": "MIT",
        "wheel": {
            "filename": wheel_path.name,
            "source": "https://example.invalid/ddddocr-1.6.1-py3-none-any.whl",
            "bytes": len(wheel_bytes),
            "sha256": wheel_sha256_override or _sha256_hex(wheel_bytes),
        },
        "assets": {
            "common_old.onnx": {
                "wheel_path": "ddddocr/common_old.onnx",
                "bytes": len(onnx_bytes),
                "sha256": onnx_sha256_override or _sha256_hex(onnx_bytes),
            },
            "charset.json": {
                "wheel_path": "ddddocr/charsets.py",
                "symbol": "CHARSET_OLD",
                "entries": len(charset_list) if charset_entries_override is None else charset_entries_override,
                "bytes": len(charset_json_bytes),
                "sha256": charset_sha256_override or _sha256_hex(charset_json_bytes),
            },
            "LICENSE": {
                "wheel_path": "ddddocr-1.6.1.dist-info/licenses/LICENSE",
                "bytes": len(license_bytes) if license_bytes is not None else 0,
                "sha256": _sha256_hex(license_bytes) if license_bytes is not None else _sha256_hex(b""),
            },
        },
    }
    manifest_path = base_dir / "ocr-manifest.json"
    manifest_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8", newline="\n")
    return manifest_path, wheel_path, manifest


def test_ocr_manifest_matches_uv_lock():
    lock_data = tomllib.loads(UV_LOCK_PATH.read_text(encoding="utf-8"))
    ddddocr_pkgs = [pkg for pkg in lock_data.get("package", []) if pkg.get("name") == "ddddocr"]
    assert len(ddddocr_pkgs) == 1
    pkg = ddddocr_pkgs[0]
    assert pkg["version"] == "1.6.1"

    wheels = pkg.get("wheels", [])
    assert len(wheels) == 1
    lock_wheel = wheels[0]

    manifest = json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))
    assert manifest["schema_version"] == 1
    assert manifest["package"] == "ddddocr"
    assert manifest["version"] == "1.6.1"
    assert manifest["license"] == "MIT"

    wheel = manifest["wheel"]
    assert wheel["filename"] == "ddddocr-1.6.1-py3-none-any.whl"
    assert wheel["source"] == lock_wheel["url"]
    assert wheel["bytes"] == lock_wheel["size"]
    assert f"sha256:{wheel['sha256']}" == lock_wheel["hash"]

    assets = manifest["assets"]
    assert set(assets) == {"common_old.onnx", "charset.json", "LICENSE"}
    assert assets["common_old.onnx"]["wheel_path"] == "ddddocr/common_old.onnx"
    assert assets["charset.json"]["wheel_path"] == "ddddocr/charsets.py"
    assert assets["charset.json"]["symbol"] == "CHARSET_OLD"
    assert assets["charset.json"]["entries"] == 8210
    assert assets["LICENSE"]["wheel_path"] == "ddddocr-1.6.1.dist-info/licenses/LICENSE"
    for entry in assets.values():
        assert isinstance(entry["bytes"], int) and entry["bytes"] > 0
        assert len(entry["sha256"]) == 64


def test_prepare_ocr_assets_script_uses_lf_and_stdlib_only():
    raw_bytes = SCRIPT_PATH.read_bytes()
    assert b"\r\n" not in raw_bytes
    tree = ast.parse(raw_bytes.decode("utf-8"), filename=str(SCRIPT_PATH))
    imported: set[str] = set()
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            for alias in node.names:
                imported.add(alias.name.split(".")[0])
        elif isinstance(node, ast.ImportFrom) and node.module:
            imported.add(node.module.split(".")[0])
    assert imported <= sys.stdlib_module_names


def test_prepare_ocr_assets_happy_path_and_license_out(tmp_path: Path, pipeline_mod):
    onnx_bytes = b"synthetic-onnx-payload-0123456789"
    license_bytes = b"MIT License\nCopyright (c) synthetic\n"
    manifest_path, wheel_path, _ = _build_synthetic_fixture(
        tmp_path,
        onnx_bytes=onnx_bytes,
        license_bytes=license_bytes,
    )

    out_dir = tmp_path / "out-ocr"
    license_out = tmp_path / "licenses" / "ddddocr-LICENSE"
    completed = subprocess.run(
        [
            sys.executable,
            str(SCRIPT_PATH),
            "--manifest",
            str(manifest_path),
            "--wheel",
            str(wheel_path),
            "--out-dir",
            str(out_dir),
            "--license-out",
            str(license_out),
        ],
        capture_output=True,
        text=True,
        check=True,
    )
    assert json.loads(completed.stdout)["source_version"] == "1.6.1"

    assert (out_dir / "common_old.onnx").read_bytes() == onnx_bytes
    expected_charset = (json.dumps(["", "A", "中", "7"], ensure_ascii=False) + "\n").encode("utf-8")
    charset_disk = (out_dir / "charset.json").read_bytes()
    assert charset_disk == expected_charset
    assert b"\r\n" not in charset_disk

    runtime_manifest_raw = (out_dir / "ocr-manifest.json").read_bytes()
    assert b"\r\n" not in runtime_manifest_raw
    runtime_manifest = json.loads(runtime_manifest_raw.decode("utf-8"))
    assert runtime_manifest == {
        "schema_version": 1,
        "source_package": "ddddocr",
        "source_version": "1.6.1",
        "files": {
            "common_old.onnx": {
                "bytes": len(onnx_bytes),
                "sha256": _sha256_hex(onnx_bytes),
            },
            "charset.json": {
                "bytes": len(expected_charset),
                "sha256": _sha256_hex(expected_charset),
            },
        },
    }
    assert "libraries" not in runtime_manifest
    assert license_out.read_bytes() == license_bytes

    # Also verify AnnAssign CHARSET_OLD syntax works via AST extraction.
    ann_dir = tmp_path / "ann"
    ann_dir.mkdir()
    ann_manifest, ann_wheel, _ = _build_synthetic_fixture(
        ann_dir,
        charset_py='CHARSET_OLD: list[str] = ["", "A", "中", "7"]\n',
    )
    ann_out = ann_dir / "out"
    pipeline_mod.prepare_ocr_assets(manifest_path=ann_manifest, wheel=ann_wheel, out_dir=ann_out)
    assert (ann_out / "charset.json").read_bytes() == expected_charset


def test_prepare_ocr_assets_rejects_bad_wheel_sha256_before_opening_zip(tmp_path: Path, monkeypatch, pipeline_mod):
    manifest_path, wheel_path, _ = _build_synthetic_fixture(
        tmp_path,
        wheel_sha256_override="0" * 64,
    )
    out_dir = tmp_path / "out"

    def fail_if_zip_opened(*_args, **_kwargs):
        raise AssertionError("ZipFile must not be opened when wheel SHA-256 fails")

    monkeypatch.setattr(zipfile, "ZipFile", fail_if_zip_opened)
    with pytest.raises(ValueError, match="sha256 mismatch"):
        pipeline_mod.prepare_ocr_assets(manifest_path=manifest_path, wheel=wheel_path, out_dir=out_dir)
    assert not out_dir.exists()

    # Also fail closed on wheel byte size mismatch with non-zip payload.
    bad_wheel = tmp_path / "bad.whl"
    bad_wheel.write_bytes(b"not-a-zip")
    with pytest.raises(ValueError, match="byte size mismatch"):
        pipeline_mod.prepare_ocr_assets(manifest_path=manifest_path, wheel=bad_wheel, out_dir=out_dir)
    assert not out_dir.exists()


def test_prepare_ocr_assets_rejects_bad_onnx_digest(tmp_path: Path, pipeline_mod):
    manifest_path, wheel_path, _ = _build_synthetic_fixture(
        tmp_path,
        onnx_sha256_override="f" * 64,
    )
    out_dir = tmp_path / "out"
    with pytest.raises(ValueError, match="common_old.onnx sha256 mismatch"):
        pipeline_mod.prepare_ocr_assets(manifest_path=manifest_path, wheel=wheel_path, out_dir=out_dir)
    assert not out_dir.exists()


@pytest.mark.parametrize(
    ("charset_py", "entries_override", "sha_override", "pattern"),
    [
        ('CHARSET_OLD = __import__("pathlib").Path("pwned").write_text("x")\n', None, None, "malformed node"),
        ('CHARSET_OLD = ("", "A", "中", "7")\n', None, None, "must evaluate to a list"),
        ('CHARSET_OLD = ["", 1, "中", "7"]\n', None, None, "must contain only strings"),
        ('CHARSET_OLD = ["", "A"]\n', 4, None, "entry count mismatch"),
        ('OTHER = ["", "A"]\n', None, None, "expected exactly one top-level assignment"),
        ('CHARSET_OLD = ["", "A"]\nCHARSET_OLD = ["", "B"]\n', None, None, "expected exactly one top-level assignment"),
        ('CHARSET_OLD = ["", "A", "中", "7"]\n', None, "a" * 64, "charset.json sha256 mismatch"),
    ],
)
def test_prepare_ocr_assets_rejects_bad_charset_old(
    tmp_path: Path,
    monkeypatch,
    pipeline_mod,
    charset_py: str,
    entries_override: int | None,
    sha_override: str | None,
    pattern: str,
):
    monkeypatch.chdir(tmp_path)
    manifest_path, wheel_path, _ = _build_synthetic_fixture(
        tmp_path,
        charset_py=charset_py,
        charset_entries_override=entries_override,
        charset_sha256_override=sha_override,
    )
    out_dir = tmp_path / "out"
    with pytest.raises(ValueError, match=pattern):
        pipeline_mod.prepare_ocr_assets(manifest_path=manifest_path, wheel=wheel_path, out_dir=out_dir)
    assert not (tmp_path / "pwned").exists()
    assert not out_dir.exists()


def test_prepare_ocr_assets_rejects_missing_license(tmp_path: Path, pipeline_mod):
    manifest_path, wheel_path, _ = _build_synthetic_fixture(tmp_path, license_bytes=None)
    out_dir = tmp_path / "out"
    license_out = tmp_path / "LICENSE"

    with pytest.raises(ValueError, match="expected exactly one archive member"):
        pipeline_mod.prepare_ocr_assets(
            manifest_path=manifest_path,
            wheel=wheel_path,
            out_dir=out_dir,
            license_out=license_out,
        )
    assert not out_dir.exists()
    assert not license_out.exists()

    with pytest.raises(ValueError, match="expected exactly one archive member"):
        pipeline_mod.prepare_ocr_assets(manifest_path=manifest_path, wheel=wheel_path, out_dir=out_dir)
    assert not out_dir.exists()


def test_prepare_ocr_assets_download_retries_and_cache_fail_closed(tmp_path: Path, monkeypatch, pipeline_mod):
    manifest_path, wheel_path, _ = _build_synthetic_fixture(tmp_path)
    wheel_payload = wheel_path.read_bytes()
    wheel_path.unlink()

    cache_dir = tmp_path / "cache"
    out_dir = tmp_path / "out"
    calls = 0

    class _FakeResponse:
        def __init__(self, data: bytes) -> None:
            self._buf = io.BytesIO(data)

        def read(self, size: int = -1) -> bytes:
            return self._buf.read(size)

        def __enter__(self) -> _FakeResponse:
            return self

        def __exit__(self, *_args) -> None:
            self._buf.close()

    def fake_urlopen(req, timeout=0):
        nonlocal calls
        calls += 1
        assert timeout > 0
        if calls == 1:
            raise urllib.error.URLError("temporary dns failure")
        if calls == 2:
            raise urllib.error.HTTPError(req.full_url, 503, "Service Unavailable", None, None)
        return _FakeResponse(wheel_payload)

    sleeps: list[float] = []
    monkeypatch.setattr(pipeline_mod.urllib.request, "urlopen", fake_urlopen)
    monkeypatch.setattr(pipeline_mod.time, "sleep", sleeps.append)

    pipeline_mod.prepare_ocr_assets(manifest_path=manifest_path, out_dir=out_dir, cache_dir=cache_dir)
    assert calls == 3
    assert len(sleeps) == 2
    cached_file = cache_dir / wheel_path.name
    assert cached_file.read_bytes() == wheel_payload
    assert list(cache_dir.glob("*.tmp")) == []

    # Cached wheel satisfies subsequent runs without hitting urlopen.
    calls = 0
    out_dir_2 = tmp_path / "out2"
    pipeline_mod.prepare_ocr_assets(manifest_path=manifest_path, out_dir=out_dir_2, cache_dir=cache_dir)
    assert calls == 0
    assert (out_dir_2 / "common_old.onnx").exists()

    # Corrupt cache fails closed without network fallback or opening ZipFile.
    cached_file.write_bytes(b"corrupted-cache-bytes")
    with pytest.raises(ValueError, match="cached wheel byte size mismatch"):
        pipeline_mod.prepare_ocr_assets(manifest_path=manifest_path, out_dir=tmp_path / "out3", cache_dir=cache_dir)
    assert calls == 0
