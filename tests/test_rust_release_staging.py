from __future__ import annotations

import gzip
import hashlib
import importlib.util
import io
import json
import re
import subprocess
import sys
import tarfile
import zipfile
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
STAGE_SCRIPT = ROOT / "scripts/release/stage_rust_assets.py"
PREFLIGHT_WORKFLOW = ROOT / ".github/workflows/release-rust-preflight.yml"
VERSION = "2.4.1"
COMMIT = "a" * 40


@pytest.fixture
def stager(monkeypatch):
    monkeypatch.syspath_prepend(str(STAGE_SCRIPT.parent))
    spec = importlib.util.spec_from_file_location("stage_rust_assets", STAGE_SCRIPT)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _write_json(path: Path, payload: object) -> bytes:
    content = (json.dumps(payload, indent=2) + "\n").encode("utf-8")
    path.write_bytes(content)
    return content


def _write_outer_checksums(root: Path) -> None:
    lines = [
        f"{_sha256_bytes(path.read_bytes())}  {path.relative_to(root).as_posix()}"
        for path in sorted(root.rglob("*"))
        if path.is_file() and path.name != "SHA256SUMS.txt"
    ]
    (root / "SHA256SUMS.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")


def _build_tar_gz(
    path: Path,
    files: dict[str, bytes],
    *,
    symlinks: dict[str, str] | None = None,
    dot_prefix: bool = False,
    compresslevel: int = 6,
) -> None:
    with (
        path.open("wb") as raw,
        gzip.GzipFile(fileobj=raw, mode="wb", filename="", mtime=0, compresslevel=compresslevel) as gz,
        tarfile.open(fileobj=gz, mode="w", format=tarfile.PAX_FORMAT) as archive,
    ):
        if dot_prefix:
            root_dir = tarfile.TarInfo(".")
            root_dir.type = tarfile.DIRTYPE
            root_dir.mode = 0o755
            archive.addfile(root_dir)
        for rel, data in sorted(files.items()):
            name = f"./{rel}" if dot_prefix else rel
            entry = tarfile.TarInfo(name)
            entry.mode = 0o755 if rel.startswith(("bin/", "lib/")) else 0o644
            entry.size = len(data)
            archive.addfile(entry, io.BytesIO(data))
        for rel, target in sorted((symlinks or {}).items()):
            name = f"./{rel}" if dot_prefix else rel
            alias = tarfile.TarInfo(name)
            alias.type = tarfile.SYMTYPE
            alias.mode = 0o777
            alias.linkname = target
            archive.addfile(alias)


def _rewrite_zip(archive_path: Path, updater) -> None:
    with zipfile.ZipFile(archive_path) as archive:
        entries = {entry.filename: archive.read(entry.filename) for entry in archive.infolist() if not entry.is_dir()}
    updater(entries)
    with zipfile.ZipFile(archive_path, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        for name, data in sorted(entries.items()):
            archive.writestr(name, data)


def _rewrite_tar_gz(archive_path: Path, updater, *, include_notify_symlink: bool = True) -> None:
    files: dict[str, bytes] = {}
    symlinks: dict[str, str] = {}
    with tarfile.open(archive_path, "r:gz") as archive:
        for entry in archive.getmembers():
            name = entry.name[2:] if entry.name.startswith("./") else entry.name
            if entry.isdir():
                continue
            if entry.issym():
                symlinks[name] = entry.linkname
            elif entry.isfile():
                handle = archive.extractfile(entry)
                assert handle is not None
                with handle:
                    files[name] = handle.read()
    updater(files, symlinks)
    if include_notify_symlink and "bin/swu-checkin-notify" not in symlinks:
        symlinks["bin/swu-checkin-notify"] = "swu-checkin"
    _build_tar_gz(archive_path, files, symlinks=symlinks)


def _ocr_assets() -> tuple[bytes, bytes, bytes]:
    model = b"synthetic-onnx-model-bytes"
    charset = b'["","0","1","A"]\n'
    manifest = json.dumps(
        {
            "schema_version": 1,
            "source_package": "ddddocr",
            "source_version": "1.6.1",
            "files": {
                "common_old.onnx": {"bytes": len(model), "sha256": _sha256_bytes(model)},
                "charset.json": {"bytes": len(charset), "sha256": _sha256_bytes(charset)},
            },
        },
        indent=2,
    ).encode("utf-8")
    return model, charset, manifest


def _list_inventory_and_files(include_ocr: bool) -> tuple[dict, dict[str, bytes]]:
    crate_lic = b"MIT license text\n"
    files_bytes: dict[str, bytes] = {
        "licenses/swu-core/LICENSE": b"repo license\n",
        "licenses/serde-1.0.0/LICENSE-MIT": crate_lic,
    }
    components = [
        {
            "name": "swu-core",
            "version": VERSION,
            "license": "MIT",
            "files": [
                {
                    "path": "licenses/swu-core/LICENSE",
                    "sha256": _sha256_bytes(files_bytes["licenses/swu-core/LICENSE"]),
                    "source": "workspace root LICENSE",
                }
            ],
        },
        {
            "name": "serde",
            "version": "1.0.0",
            "license": "MIT",
            "files": [
                {
                    "path": "licenses/serde-1.0.0/LICENSE-MIT",
                    "sha256": _sha256_bytes(crate_lic),
                    "source": "crate serde==1.0.0: LICENSE-MIT",
                }
            ],
        },
    ]
    if include_ocr:
        ort_lic = b"Microsoft.ML.OnnxRuntime MIT license\n"
        ddddocr_lic = b"ddddocr MIT license\n"
        files_bytes["licenses/onnxruntime/LICENSE"] = ort_lic
        files_bytes["licenses/ddddocr/LICENSE"] = ddddocr_lic
        components.extend(
            [
                {
                    "name": "Microsoft.ML.OnnxRuntime",
                    "version": "1.23.2",
                    "license": "MIT",
                    "files": [
                        {
                            "path": "licenses/onnxruntime/LICENSE",
                            "sha256": _sha256_bytes(ort_lic),
                            "source": "Microsoft.ML.OnnxRuntime==1.23.2: LICENSE",
                        }
                    ],
                },
                {
                    "name": "ddddocr",
                    "version": "1.6.1",
                    "license": "MIT",
                    "files": [
                        {
                            "path": "licenses/ddddocr/LICENSE",
                            "sha256": _sha256_bytes(ddddocr_lic),
                            "source": "ddddocr==1.6.1: LICENSE",
                        }
                    ],
                },
            ]
        )
    return {"schema_version": 1, "components": components, "missing": []}, files_bytes


@pytest.fixture
def rust_inputs(tmp_path: Path) -> dict:
    license_file = tmp_path / "LICENSE"
    license_bytes = b"MIT License\n\nCopyright (c) MatchAll\n"
    license_file.write_bytes(license_bytes)

    model_bytes, charset_bytes, ocr_manifest_bytes = _ocr_assets()
    desktop_inv, desktop_lic_files = _list_inventory_and_files(include_ocr=True)
    desktop_inv_bytes = (json.dumps(desktop_inv, indent=2) + "\n").encode("utf-8")

    # Windows x64
    windows_dir = tmp_path / "windows"
    windows_dir.mkdir()
    win_info = {
        "application_version": VERSION,
        "developer": "MatchAll",
        "source_commit": COMMIT,
        "source_dirty": False,
        "architecture": "AMD64",
        "signature": "unsigned",
        "preview": True,
        "ocr_bundled": True,
    }
    win_info_bytes = _write_json(windows_dir / "BUILD-INFO.json", win_info)
    (windows_dir / "LICENSE-INVENTORY.json").write_bytes(desktop_inv_bytes)
    (windows_dir / "TOOLCHAIN.txt").write_text("rustc 1.89.0\n", encoding="utf-8")
    (windows_dir / f"SWUCheckin-{VERSION}-win-x64-Setup.exe").write_bytes(b"MZsynthetic-inno-installer")
    # Also simulate unpacked SWUCheckin/ merged from the second Windows artifact.
    unpacked_exe = windows_dir / "SWUCheckin" / "SWUCheckin.exe"
    unpacked_exe.parent.mkdir()
    unpacked_exe.write_bytes(b"MZdesktop")

    win_portable = windows_dir / f"SWUCheckin-{VERSION}-win-x64-Portable.zip"
    with zipfile.ZipFile(win_portable, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("SWUCheckin/SWUCheckin.exe", b"MZdesktop")
        archive.writestr("SWUCheckin/swu-checkin.exe", b"MZcli")
        archive.writestr("SWUCheckin/onnxruntime.dll", b"MZort-dll")
        archive.writestr("SWUCheckin/ocr/common_old.onnx", model_bytes)
        archive.writestr("SWUCheckin/ocr/charset.json", charset_bytes)
        archive.writestr("SWUCheckin/ocr/ocr-manifest.json", ocr_manifest_bytes)
        archive.writestr("SWUCheckin/LICENSE", license_bytes)
        archive.writestr("SWUCheckin/BUILD-INFO.json", win_info_bytes)
        archive.writestr("SWUCheckin/LICENSE-INVENTORY.json", desktop_inv_bytes)
        for rel, data in desktop_lic_files.items():
            archive.writestr(f"SWUCheckin/build-info/{rel}", data)
    (windows_dir / f"{win_portable.name}.sha256").write_text(
        f"{_sha256_bytes(win_portable.read_bytes())}  {win_portable.name}\n",
        encoding="utf-8",
    )
    _write_outer_checksums(windows_dir)

    # macOS arm64 & x86_64
    mac_dirs: dict[str, Path] = {}
    for arch in ("arm64", "x86_64"):
        mac_dir = tmp_path / f"macos-{arch}"
        mac_dir.mkdir()
        mac_info = {
            "application_version": VERSION,
            "developer": "MatchAll",
            "source_commit": COMMIT,
            "commit": COMMIT,
            "source_dirty": False,
            "architecture": arch,
            "preview": True,
            "signature": "ad-hoc; no Developer ID",
            "notarized": False,
            "ocr_bundled": True,
        }
        mac_info_bytes = _write_json(mac_dir / "BUILD-INFO.json", mac_info)
        (mac_dir / "LICENSE-INVENTORY.json").write_bytes(desktop_inv_bytes)

        app_zip = mac_dir / f"SWUCheckin-{VERSION}-macos15-{arch}-preview.zip"
        with zipfile.ZipFile(app_zip, "w", compression=zipfile.ZIP_DEFLATED) as archive:
            archive.writestr("SWUCheckin.app/Contents/MacOS/SWUCheckin", b"macho-desktop")
            archive.writestr("SWUCheckin.app/Contents/MacOS/swu-checkin", b"macho-cli")
            archive.writestr("SWUCheckin.app/Contents/Frameworks/libonnxruntime.dylib", b"macho-ort")
            archive.writestr("SWUCheckin.app/Contents/Resources/ocr/common_old.onnx", model_bytes)
            archive.writestr("SWUCheckin.app/Contents/Resources/ocr/charset.json", charset_bytes)
            archive.writestr("SWUCheckin.app/Contents/Resources/ocr/ocr-manifest.json", ocr_manifest_bytes)
            archive.writestr("SWUCheckin.app/Contents/Resources/LICENSE", license_bytes)
            archive.writestr("SWUCheckin.app/Contents/Resources/build-info/BUILD-INFO.json", mac_info_bytes)
            archive.writestr("SWUCheckin.app/Contents/Resources/build-info/LICENSE-INVENTORY.json", desktop_inv_bytes)
            for rel, data in desktop_lic_files.items():
                archive.writestr(f"SWUCheckin.app/Contents/Resources/build-info/{rel}", data)

        cli_tar = mac_dir / f"swu-checkin-{VERSION}-macos15-{arch}.tar.gz"
        cli_files = {
            "bin/swu-checkin": b"macho-standalone-cli",
            "LICENSE": license_bytes,
            "BUILD-INFO.json": mac_info_bytes,
            "LICENSE-INVENTORY.json": desktop_inv_bytes,
            **desktop_lic_files,
        }
        cli_sums = "".join(f"{_sha256_bytes(data)}  {rel}\n" for rel, data in sorted(cli_files.items())).encode("utf-8")
        cli_files["SHA256SUMS.txt"] = cli_sums
        _build_tar_gz(cli_tar, cli_files, dot_prefix=True)
        _write_outer_checksums(mac_dir)
        mac_dirs[arch] = mac_dir

    # Linux x86_64 & aarch64 (no-ocr & with-ocr)
    linux_dirs: dict[str, Path] = {}
    for arch in ("x86_64", "aarch64"):
        target = f"{arch}-unknown-linux-gnu"
        for with_ocr in (False, True):
            ocr_tag = "with-ocr" if with_ocr else "no-ocr"
            key = f"linux_{'x64' if arch == 'x86_64' else 'arm64'}_{'with_ocr' if with_ocr else 'no_ocr'}"
            ldir = tmp_path / f"linux-{arch}-{ocr_tag}"
            ldir.mkdir()

            tar_files: dict[str, bytes] = {
                "bin/swu-checkin": b"\x7fELF-linux-cli",
                "LICENSE": license_bytes,
                "deploy/systemd/swu-checkin.service": b"[Unit]\nDescription=SWU Check-in\n",
                "licenses/serde-1.0.0/LICENSE-MIT": b"MIT license text\n",
            }
            linux_components = [
                {
                    "name": "swu-cli",
                    "version": VERSION,
                    "license": "MIT",
                    "files": {"LICENSE": _sha256_bytes(license_bytes)},
                },
                {
                    "name": "serde",
                    "version": "1.0.0",
                    "license": "MIT",
                    "files": {"licenses/serde-1.0.0/LICENSE-MIT": _sha256_bytes(b"MIT license text\n")},
                },
            ]
            if with_ocr:
                ort_lic = b"Microsoft.ML.OnnxRuntime MIT license\n"
                ddddocr_lic = b"ddddocr MIT license\n"
                tar_files["lib/libonnxruntime.so"] = b"\x7fELF-ort-so"
                tar_files["ocr/common_old.onnx"] = model_bytes
                tar_files["ocr/charset.json"] = charset_bytes
                tar_files["ocr/ocr-manifest.json"] = ocr_manifest_bytes
                tar_files["licenses/onnxruntime-1.23.2/LICENSE"] = ort_lic
                tar_files["licenses/ddddocr-1.6.1/LICENSE"] = ddddocr_lic
                linux_components.extend(
                    [
                        {
                            "name": "Microsoft.ML.OnnxRuntime",
                            "version": "1.23.2",
                            "license": "MIT",
                            "files": {"licenses/onnxruntime-1.23.2/LICENSE": _sha256_bytes(ort_lic)},
                        },
                        {
                            "name": "ddddocr",
                            "version": "1.6.1",
                            "license": "MIT",
                            "files": {"licenses/ddddocr-1.6.1/LICENSE": _sha256_bytes(ddddocr_lic)},
                        },
                    ]
                )

            tar_files["LICENSE-INVENTORY.json"] = (json.dumps(linux_components, indent=2) + "\n").encode("utf-8")
            tar_files["BUILD-INFO.json"] = (
                json.dumps(
                    {
                        "arch": arch,
                        "commit": COMMIT,
                        "maximum_glibc": "2.28",
                        "ocr": with_ocr,
                        "profile": "release",
                        "rpath": "$ORIGIN/../lib",
                        "rustc": "rustc 1.89.0",
                        "target": target,
                        "version": VERSION,
                    },
                    indent=2,
                )
                + "\n"
            ).encode("utf-8")
            tar_files["SHA256SUMS.txt"] = "".join(
                f"{_sha256_bytes(data)}  {rel}\n" for rel, data in sorted(tar_files.items())
            ).encode("utf-8")

            archive_name = f"swu-checkin-{VERSION}-linux-{arch}-{ocr_tag}.tar.gz"
            archive_path = ldir / archive_name
            _build_tar_gz(archive_path, tar_files, symlinks={"bin/swu-checkin-notify": "swu-checkin"})
            _write_outer_checksums(ldir)

            budget = 25 * 1024 * 1024 if with_ocr else 6 * 1024 * 1024
            archive_bytes = archive_path.stat().st_size
            _write_json(
                ldir / "METRICS.json",
                {
                    "arch": arch,
                    "archive": archive_name,
                    "archive_bytes": archive_bytes,
                    "archive_sha256": _sha256_bytes(archive_path.read_bytes()),
                    "binary_bytes": len(tar_files["bin/swu-checkin"]),
                    "budget_bytes": budget,
                    "cold_start_ms": 1.2,
                    "commit": COMMIT,
                    "first_ocr_ms": None,
                    "maximum_glibc": "2.28",
                    "ocr": with_ocr,
                    "peak_rss_kb": 4096,
                    "target": target,
                    "unpacked_regular_bytes": sum(len(v) for v in tar_files.values()),
                    "version": VERSION,
                    "within_budget": archive_bytes <= budget,
                },
            )
            linux_dirs[key] = ldir

    return {
        **linux_dirs,
        "windows_dir": windows_dir,
        "macos_arm64_dir": mac_dirs["arm64"],
        "macos_x86_64_dir": mac_dirs["x86_64"],
        "version": VERSION,
        "commit": COMMIT,
        "output": tmp_path / "staged",
        "repository_license": license_file,
    }


def test_happy_path_stages_all_10_packages_manifests_metrics_and_checksums(stager, rust_inputs: dict):
    result = stager.stage_rust_assets(**rust_inputs)

    assert result["version"] == VERSION
    assert result["source_commit"] == COMMIT
    assert len(result["assets"]) == 10

    expected_deliverables = {
        f"SWUCheckin-{VERSION}-win-x64-Portable.zip",
        f"SWUCheckin-{VERSION}-win-x64-Setup.exe",
        f"SWUCheckin-{VERSION}-macos15-arm64-preview.zip",
        f"swu-checkin-{VERSION}-macos15-arm64.tar.gz",
        f"SWUCheckin-{VERSION}-macos15-x86_64-preview.zip",
        f"swu-checkin-{VERSION}-macos15-x86_64.tar.gz",
        f"swu-checkin-{VERSION}-linux-x86_64-no-ocr.tar.gz",
        f"swu-checkin-{VERSION}-linux-aarch64-no-ocr.tar.gz",
        f"swu-checkin-{VERSION}-linux-x86_64-with-ocr.tar.gz",
        f"swu-checkin-{VERSION}-linux-aarch64-with-ocr.tar.gz",
    }
    assert {asset["name"] for asset in result["assets"]} == expected_deliverables

    output = rust_inputs["output"]
    for name in expected_deliverables:
        assert (output / name).is_file()
    for supporting in (
        "LICENSE",
        "WINDOWS-BUILD-INFO.json",
        "WINDOWS-LICENSE-INVENTORY.json",
        "MACOS-ARM64-BUILD-INFO.json",
        "MACOS-ARM64-LICENSE-INVENTORY.json",
        "MACOS-X86_64-BUILD-INFO.json",
        "MACOS-X86_64-LICENSE-INVENTORY.json",
        "LINUX-X86_64-NO-OCR-BUILD-INFO.json",
        "LINUX-X86_64-NO-OCR-LICENSE-INVENTORY.json",
        "LINUX-AARCH64-NO-OCR-BUILD-INFO.json",
        "LINUX-AARCH64-NO-OCR-LICENSE-INVENTORY.json",
        "LINUX-X86_64-WITH-OCR-BUILD-INFO.json",
        "LINUX-X86_64-WITH-OCR-LICENSE-INVENTORY.json",
        "LINUX-AARCH64-WITH-OCR-BUILD-INFO.json",
        "LINUX-AARCH64-WITH-OCR-LICENSE-INVENTORY.json",
        "RUST-METRICS-SUMMARY.json",
        "RUST-ASSET-MANIFEST.json",
        "SHA256SUMS.txt",
    ):
        assert (output / supporting).is_file()

    verified = stager._verify_checksums(output)
    assert expected_deliverables <= verified
    for asset in result["assets"]:
        assert asset["sha256"] == stager.sha256(output / asset["name"])
        assert asset["size"] == (output / asset["name"]).stat().st_size

    metrics_summary = json.loads((output / "RUST-METRICS-SUMMARY.json").read_text(encoding="utf-8"))
    assert len(metrics_summary["linux"]) == 4
    assert len(metrics_summary["budgets"]) == 9


def test_cli_entrypoint_stages_cleanly(rust_inputs: dict, tmp_path: Path):
    cli_out = tmp_path / "cli-staged"
    completed = subprocess.run(
        [
            sys.executable,
            str(STAGE_SCRIPT),
            "--linux-x64-no-ocr",
            str(rust_inputs["linux_x64_no_ocr"]),
            "--linux-arm64-no-ocr",
            str(rust_inputs["linux_arm64_no_ocr"]),
            "--linux-x64-with-ocr",
            str(rust_inputs["linux_x64_with_ocr"]),
            "--linux-arm64-with-ocr",
            str(rust_inputs["linux_arm64_with_ocr"]),
            "--windows-dir",
            str(rust_inputs["windows_dir"]),
            "--macos-arm64-dir",
            str(rust_inputs["macos_arm64_dir"]),
            "--macos-x86-64-dir",
            str(rust_inputs["macos_x86_64_dir"]),
            "--version",
            VERSION,
            "--commit",
            COMMIT,
            "--repository-license",
            str(rust_inputs["repository_license"]),
            "--output",
            str(cli_out),
        ],
        capture_output=True,
        text=True,
        check=False,
    )
    assert completed.returncode == 0, completed.stderr
    assert json.loads(completed.stdout)["assets"] == 10
    assert (cli_out / "SHA256SUMS.txt").is_file()


@pytest.mark.parametrize("target_key", ["windows_dir", "macos_arm64_dir", "macos_x86_64_dir"])
def test_fails_when_desktop_ocr_bundled_is_false(stager, rust_inputs: dict, target_key: str):
    root = rust_inputs[target_key]
    info = json.loads((root / "BUILD-INFO.json").read_bytes())
    info["ocr_bundled"] = False
    info_bytes = _write_json(root / "BUILD-INFO.json", info)
    archive = next(root.glob("*.zip"))
    _rewrite_zip(
        archive,
        lambda entries: entries.__setitem__(
            next(name for name in entries if name.endswith("BUILD-INFO.json")),
            info_bytes,
        ),
    )
    if target_key == "windows_dir":
        portable = next(root.glob("*-Portable.zip"))
        (root / f"{portable.name}.sha256").write_text(
            f"{_sha256_bytes(portable.read_bytes())}  {portable.name}\n",
            encoding="utf-8",
        )
    _write_outer_checksums(root)

    with pytest.raises(ValueError, match="BUILD-INFO.json provenance mismatch"):
        stager.stage_rust_assets(**rust_inputs)
    assert not rust_inputs["output"].exists()


def test_fails_when_ocr_model_missing_from_windows_portable_zip(stager, rust_inputs: dict):
    root = rust_inputs["windows_dir"]
    portable = next(root.glob("*-Portable.zip"))
    _rewrite_zip(portable, lambda entries: entries.pop("SWUCheckin/ocr/common_old.onnx"))
    (root / f"{portable.name}.sha256").write_text(
        f"{_sha256_bytes(portable.read_bytes())}  {portable.name}\n",
        encoding="utf-8",
    )
    _write_outer_checksums(root)

    with pytest.raises(ValueError, match="missing or empty OCR asset"):
        stager.stage_rust_assets(**rust_inputs)
    assert not rust_inputs["output"].exists()


def test_fails_when_ocr_model_missing_from_macos_app_zip(stager, rust_inputs: dict):
    root = rust_inputs["macos_arm64_dir"]
    app_zip = next(root.glob("*-preview.zip"))
    _rewrite_zip(app_zip, lambda entries: entries.pop("SWUCheckin.app/Contents/Resources/ocr/common_old.onnx"))
    _write_outer_checksums(root)

    with pytest.raises(ValueError, match="missing or empty OCR asset"):
        stager.stage_rust_assets(**rust_inputs)
    assert not rust_inputs["output"].exists()


def test_fails_when_ocr_model_missing_from_linux_with_ocr_tarball(stager, rust_inputs: dict):
    root = rust_inputs["linux_x64_with_ocr"]
    tar_path = next(root.glob("*.tar.gz"))

    def remove_model(files: dict[str, bytes], _symlinks: dict[str, str]) -> None:
        files.pop("ocr/common_old.onnx")
        files["SHA256SUMS.txt"] = "".join(
            f"{_sha256_bytes(data)}  {rel}\n" for rel, data in sorted(files.items()) if rel != "SHA256SUMS.txt"
        ).encode("utf-8")

    _rewrite_tar_gz(tar_path, remove_model)
    metrics = json.loads((root / "METRICS.json").read_bytes())
    metrics["archive_bytes"] = tar_path.stat().st_size
    metrics["archive_sha256"] = _sha256_bytes(tar_path.read_bytes())
    _write_json(root / "METRICS.json", metrics)
    _write_outer_checksums(root)

    with pytest.raises(ValueError, match="missing or empty OCR asset"):
        stager.stage_rust_assets(**rust_inputs)
    assert not rust_inputs["output"].exists()


def test_fails_when_ddddocr_missing_from_windows_and_linux_inventories(stager, rust_inputs: dict):
    win = rust_inputs["windows_dir"]
    inv = json.loads((win / "LICENSE-INVENTORY.json").read_bytes())
    inv["components"] = [c for c in inv["components"] if c["name"] != "ddddocr"]
    inv_bytes = _write_json(win / "LICENSE-INVENTORY.json", inv)
    portable = next(win.glob("*-Portable.zip"))
    _rewrite_zip(portable, lambda entries: entries.__setitem__("SWUCheckin/LICENSE-INVENTORY.json", inv_bytes))
    (win / f"{portable.name}.sha256").write_text(
        f"{_sha256_bytes(portable.read_bytes())}  {portable.name}\n",
        encoding="utf-8",
    )
    _write_outer_checksums(win)

    with pytest.raises(ValueError, match="missing required OCR components: ddddocr"):
        stager.stage_rust_assets(**rust_inputs)


def test_fails_when_ddddocr_missing_from_linux_with_ocr_inventory(stager, rust_inputs: dict):
    root = rust_inputs["linux_arm64_with_ocr"]
    tar_path = next(root.glob("*.tar.gz"))

    def strip_ddddocr(files: dict[str, bytes], _symlinks: dict[str, str]) -> None:
        comps = [c for c in json.loads(files["LICENSE-INVENTORY.json"]) if c["name"] != "ddddocr"]
        files["LICENSE-INVENTORY.json"] = (json.dumps(comps, indent=2) + "\n").encode("utf-8")
        files["SHA256SUMS.txt"] = "".join(
            f"{_sha256_bytes(data)}  {rel}\n" for rel, data in sorted(files.items()) if rel != "SHA256SUMS.txt"
        ).encode("utf-8")

    _rewrite_tar_gz(tar_path, strip_ddddocr)
    metrics = json.loads((root / "METRICS.json").read_bytes())
    metrics["archive_bytes"] = tar_path.stat().st_size
    metrics["archive_sha256"] = _sha256_bytes(tar_path.read_bytes())
    _write_json(root / "METRICS.json", metrics)
    _write_outer_checksums(root)

    with pytest.raises(ValueError, match="missing required OCR components: ddddocr"):
        stager.stage_rust_assets(**rust_inputs)


@pytest.mark.parametrize(
    ("input_key", "glob_pattern", "limit_bytes"),
    [
        ("linux_x64_no_ocr", "*-no-ocr.tar.gz", 6 * 1024 * 1024),
        ("linux_x64_with_ocr", "*-with-ocr.tar.gz", 25 * 1024 * 1024),
        ("windows_dir", "*-Portable.zip", 35 * 1024 * 1024),
        ("macos_arm64_dir", "*-preview.zip", 35 * 1024 * 1024),
        ("macos_x86_64_dir", "*.tar.gz", 6 * 1024 * 1024),
    ],
)
def test_fails_when_archive_exceeds_size_budget(
    stager,
    rust_inputs: dict,
    input_key: str,
    glob_pattern: str,
    limit_bytes: int,
):
    root = rust_inputs[input_key]
    archive_path = next(root.glob(glob_pattern))
    # Pad archive past the budget without waiting on heavy compression.
    padding = b"\x00" * (limit_bytes - archive_path.stat().st_size + 64)
    if archive_path.suffix == ".zip":
        with zipfile.ZipFile(archive_path, "a", compression=zipfile.ZIP_STORED) as zf:
            zf.writestr("SWUCheckin/bloat.bin" if "windows" in input_key else "SWUCheckin.app/bloat.bin", padding)
        if input_key == "windows_dir":
            (root / f"{archive_path.name}.sha256").write_text(
                f"{_sha256_bytes(archive_path.read_bytes())}  {archive_path.name}\n",
                encoding="utf-8",
            )
    else:
        with gzip.GzipFile(archive_path, mode="wb", compresslevel=0) as gz:
            gz.write(b"\x00" * (limit_bytes + 64))
        if (root / "METRICS.json").exists():
            metrics = json.loads((root / "METRICS.json").read_bytes())
            metrics["archive_bytes"] = archive_path.stat().st_size
            metrics["archive_sha256"] = _sha256_bytes(archive_path.read_bytes())
            _write_json(root / "METRICS.json", metrics)
    _write_outer_checksums(root)

    with pytest.raises(ValueError, match="exceeds .*budget"):
        stager.stage_rust_assets(**rust_inputs)
    assert not rust_inputs["output"].exists()


@pytest.mark.parametrize("bad_glibc", ["2.29", "2.31", "2.34"])
def test_fails_when_maximum_glibc_exceeds_2_28(stager, rust_inputs: dict, bad_glibc: str):
    root = rust_inputs["linux_x64_no_ocr"]
    metrics = json.loads((root / "METRICS.json").read_bytes())
    metrics["maximum_glibc"] = bad_glibc
    _write_json(root / "METRICS.json", metrics)

    with pytest.raises(ValueError, match="GLIBC_2.28 ceiling"):
        stager.stage_rust_assets(**rust_inputs)
    assert not rust_inputs["output"].exists()


def test_fails_when_producer_sha256sums_is_tampered(stager, rust_inputs: dict):
    root = rust_inputs["linux_arm64_no_ocr"]
    tar_path = next(root.glob("*.tar.gz"))
    with tar_path.open("ab") as handle:
        handle.write(b"tampered")

    with pytest.raises(ValueError, match="producer checksum mismatch"):
        stager.stage_rust_assets(**rust_inputs)
    assert not rust_inputs["output"].exists()


def test_fails_when_linux_tarball_contains_unexpected_symlink_in_ocr(stager, rust_inputs: dict):
    root = rust_inputs["linux_x64_with_ocr"]
    tar_path = next(root.glob("*.tar.gz"))

    def inject_symlink(_files: dict[str, bytes], symlinks: dict[str, str]) -> None:
        symlinks["ocr/evil-link"] = "../LICENSE"

    _rewrite_tar_gz(tar_path, inject_symlink)
    metrics = json.loads((root / "METRICS.json").read_bytes())
    metrics["archive_bytes"] = tar_path.stat().st_size
    metrics["archive_sha256"] = _sha256_bytes(tar_path.read_bytes())
    _write_json(root / "METRICS.json", metrics)
    _write_outer_checksums(root)

    with pytest.raises(ValueError, match="unexpected symbolic link"):
        stager.stage_rust_assets(**rust_inputs)


def test_fails_when_tarball_has_duplicate_dot_slash_member_or_traversal(stager, rust_inputs: dict):
    root = rust_inputs["macos_arm64_dir"]
    cli_tar = next(root.glob("*.tar.gz"))
    with (
        cli_tar.open("wb") as raw,
        gzip.GzipFile(fileobj=raw, mode="wb") as gz,
        tarfile.open(fileobj=gz, mode="w") as archive,
    ):
        for name in ("./BUILD-INFO.json", "BUILD-INFO.json"):
            entry = tarfile.TarInfo(name)
            entry.size = 2
            archive.addfile(entry, io.BytesIO(b"{}"))
    _write_outer_checksums(root)

    with pytest.raises(ValueError, match="duplicate tar archive path"):
        stager.stage_rust_assets(**rust_inputs)


def test_fails_when_ocr_manifest_disagrees_with_bundled_model(stager, rust_inputs: dict):
    root = rust_inputs["windows_dir"]
    portable = next(root.glob("*-Portable.zip"))
    _rewrite_zip(
        portable,
        lambda entries: entries.__setitem__(
            "SWUCheckin/ocr/ocr-manifest.json",
            json.dumps({"common_old.onnx": "0" * 64, "charset.json": "0" * 64}).encode("utf-8"),
        ),
    )
    (root / f"{portable.name}.sha256").write_text(
        f"{_sha256_bytes(portable.read_bytes())}  {portable.name}\n",
        encoding="utf-8",
    )
    _write_outer_checksums(root)

    with pytest.raises(ValueError, match="disagrees with ocr-manifest.json"):
        stager.stage_rust_assets(**rust_inputs)


def test_refuses_to_overwrite_non_empty_output_dir(stager, rust_inputs: dict):
    output = rust_inputs["output"]
    output.mkdir()
    (output / "existing.txt").write_text("keep", encoding="utf-8")

    with pytest.raises(ValueError, match="refusing to overwrite"):
        stager.stage_rust_assets(**rust_inputs)


@pytest.mark.parametrize("bad_name", ["../escape", "./../escape"])
def test_fails_when_tarball_has_path_traversal(stager, rust_inputs: dict, bad_name: str):
    root = rust_inputs["macos_x86_64_dir"]
    cli_tar = next(root.glob("*.tar.gz"))
    with (
        cli_tar.open("wb") as raw,
        gzip.GzipFile(fileobj=raw, mode="wb") as gz,
        tarfile.open(fileobj=gz, mode="w") as archive,
    ):
        entry = tarfile.TarInfo(bad_name)
        entry.size = 4
        archive.addfile(entry, io.BytesIO(b"evil"))
    _write_outer_checksums(root)

    with pytest.raises(RuntimeError, match="unsafe archive path"):
        stager.stage_rust_assets(**rust_inputs)
    assert not rust_inputs["output"].exists()


def test_fails_when_zip_contains_symlink(stager, rust_inputs: dict):
    root = rust_inputs["windows_dir"]
    portable = next(root.glob("*-Portable.zip"))
    with zipfile.ZipFile(portable, "a") as archive:
        entry = zipfile.ZipInfo("SWUCheckin/link")
        entry.create_system = 3
        entry.external_attr = 0o120777 << 16
        archive.writestr(entry, "../../escape")
    (root / f"{portable.name}.sha256").write_text(
        f"{_sha256_bytes(portable.read_bytes())}  {portable.name}\n",
        encoding="utf-8",
    )
    _write_outer_checksums(root)

    with pytest.raises(ValueError, match="symbolic link"):
        stager.stage_rust_assets(**rust_inputs)


def test_fails_when_linux_no_ocr_bundles_ort(stager, rust_inputs: dict):
    root = rust_inputs["linux_x64_no_ocr"]
    tar_path = next(root.glob("*.tar.gz"))

    def inject_ort(files: dict[str, bytes], _symlinks: dict[str, str]) -> None:
        files["lib/libonnxruntime.so"] = b"unexpected"
        files["SHA256SUMS.txt"] = "".join(
            f"{_sha256_bytes(data)}  {rel}\n" for rel, data in sorted(files.items()) if rel != "SHA256SUMS.txt"
        ).encode("utf-8")

    _rewrite_tar_gz(tar_path, inject_ort)
    metrics = json.loads((root / "METRICS.json").read_bytes())
    metrics["archive_bytes"] = tar_path.stat().st_size
    metrics["archive_sha256"] = _sha256_bytes(tar_path.read_bytes())
    _write_json(root / "METRICS.json", metrics)
    _write_outer_checksums(root)

    with pytest.raises(ValueError, match="unexpectedly contains OCR/ORT assets"):
        stager.stage_rust_assets(**rust_inputs)


def test_fails_when_bundled_license_text_differs_from_repository(stager, rust_inputs: dict):
    root = rust_inputs["macos_x86_64_dir"]
    app_zip = next(root.glob("*-preview.zip"))
    _rewrite_zip(
        app_zip,
        lambda entries: entries.__setitem__("SWUCheckin.app/Contents/Resources/LICENSE", b"Wrong license\n"),
    )
    _write_outer_checksums(root)

    with pytest.raises(ValueError, match="LICENSE differs from repository LICENSE"):
        stager.stage_rust_assets(**rust_inputs)


def test_release_rust_preflight_workflow_security_and_pinning_policy():
    workflow = PREFLIGHT_WORKFLOW.read_text(encoding="utf-8")

    assert "name: Rust release preflight\n" in workflow
    assert "\npermissions:\n  contents: read\n" in workflow
    assert "contents: write" not in workflow
    assert "secrets:" not in workflow
    assert "persist-credentials: false" in workflow

    for reusable in (
        "./.github/workflows/rust-cli.yml",
        "./.github/workflows/windows-desktop-rust.yml",
        "./.github/workflows/macos-desktop-rust.yml",
    ):
        assert f"uses: {reusable}" in workflow
    assert workflow.count("ref: ${{ github.sha }}") == 4
    assert "include_ocr: true" in workflow
    assert "needs: [linux-cli, windows-rust, macos-rust]" in workflow

    # Every external GitHub Action must be pinned to a full 40-hex commit SHA.
    external_uses = [
        line.strip() for line in workflow.splitlines() if "uses:" in line and "./.github/workflows/" not in line
    ]
    assert external_uses
    for line in external_uses:
        assert re.search(r"uses:\s+[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+@[0-9a-f]{40}\b", line), line

    assert "actions/checkout@fbc6f3992d24b796d5a048ff273f7fcc4a7b6c09" in workflow
    assert "actions/download-artifact@d3f86a106a0bac45b974a628896c90dbdf5c8093" in workflow
    assert "actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02" in workflow
    assert "merge-multiple: true" in workflow
    assert "scripts/release/stage_rust_assets.py" in workflow
    assert '--commit "$GITHUB_SHA"' in workflow
    assert "--output rust-staged" in workflow
    assert "sha256sum -c SHA256SUMS.txt" in workflow
    assert "rust-release-staged-${{ github.sha }}" in workflow


def test_stages_release_notes_and_covers_in_checksums(stager, rust_inputs: dict, tmp_path: Path):
    notes = tmp_path / "v3.0.0.md"
    notes_text = "# v3.0.0 · MatchAll\n\nOfficial Rust release notes.\n"
    notes.write_text(notes_text, encoding="utf-8", newline="\n")

    output = tmp_path / "staged-with-notes"
    rust_inputs["output"] = output
    rust_inputs["notes"] = notes
    stager.stage_rust_assets(**rust_inputs)

    staged_notes = output / "RELEASE-NOTES.md"
    assert staged_notes.is_file()
    assert staged_notes.read_text(encoding="utf-8") == notes_text
    sums = (output / "SHA256SUMS.txt").read_text(encoding="utf-8").splitlines()
    expected_digest = _sha256_bytes(notes_text.encode("utf-8"))
    assert f"{expected_digest}  RELEASE-NOTES.md" in sums
    assert len(list(output.iterdir())) == 29
