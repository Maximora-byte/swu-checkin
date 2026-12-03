"""Distribution gates exercise omission, forgery, and unreviewed dependency changes."""

import hashlib
import importlib.util
import json
import struct
import subprocess
from io import BytesIO
from pathlib import Path
from zipfile import ZipFile

import pytest

ROOT = Path(__file__).resolve().parents[1]
ASSETS = ROOT / "android/app/src/main/assets/licenses"


def load_script(name, relative):
    spec = importlib.util.spec_from_file_location(name, ROOT / relative)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def digest(data):
    return hashlib.sha256(data).hexdigest()


def make_elf64(*, align=16384):
    data = bytearray(120)
    data[:6] = b"\x7fELF\x02\x01"
    struct.pack_into("<Q", data, 32, 64)
    struct.pack_into("<HH", data, 54, 56, 1)
    struct.pack_into("<IIQQQQQQ", data, 64, 1, 5, 0, 0, 0, 1, 1, align)
    return bytes(data)


def license_fixture(tmp_path, monkeypatch):
    verifier = load_script("android_license_verifier", "scripts/android/verify_apk.py")
    notice = b"Copyright fixture author\nPermission granted for redistribution\n"
    pinned_native = b"\x7fELF fixture pinned third-party library"
    built_native = make_elf64()
    manifest = {
        "schema_version": 2,
        "license_files": [
            {
                "path": "assets/licenses/fixture.txt",
                "sha256": digest(notice),
                "source": "repository:LICENSE",
            }
        ],
        "rust_crates": [
            {
                "name": "fixture-crate",
                "version": "1.0.0",
                "license": "MIT",
                "license_files": ["assets/licenses/fixture.txt"],
            }
        ],
        "native_files": [
            {"path": "lib/arm64-v8a/fixture-pinned.so", "sha256": digest(pinned_native)},
            {"path": "lib/arm64-v8a/libswu_android_ffi.so", "built_from_source": True},
        ],
        "maven_components": [],
    }
    expected = json.dumps(manifest).encode()
    assets = tmp_path / "reviewed"
    assets.mkdir()
    (assets / "inventory.json").write_bytes(expected)
    monkeypatch.setattr(verifier, "LICENSE_ASSETS", assets)
    outer = {
        "assets/licenses/inventory.json": expected,
        "assets/licenses/fixture.txt": notice,
        "lib/arm64-v8a/fixture-pinned.so": pinned_native,
        "lib/arm64-v8a/libswu_android_ffi.so": built_native,
    }
    return verifier, assets, outer


def zipped(files):
    data = BytesIO()
    with ZipFile(data, "w") as archive:
        for path, payload in files.items():
            archive.writestr(path, payload)
    return data


def verify_fixture(verifier, outer):
    with ZipFile(zipped(outer)) as archive:
        return verifier.verify_licenses(archive)


def test_licenses_are_checked_in_actual_apk_archive(tmp_path, monkeypatch):
    verifier, _assets, outer = license_fixture(tmp_path, monkeypatch)
    summary = verify_fixture(verifier, outer)
    assert summary == {"license_assets": 1, "rust_crates": 1, "native_files": 2, "maven_components": 0}
    del outer["assets/licenses/fixture.txt"]
    with pytest.raises(ValueError, match="missing distribution notice"):
        verify_fixture(verifier, outer)


def test_notice_tampering_cannot_be_hidden_by_rewriting_apk_inventory(tmp_path, monkeypatch):
    verifier, _assets, outer = license_fixture(tmp_path, monkeypatch)
    outer["assets/licenses/fixture.txt"] = b"replaced notice"
    with pytest.raises(ValueError, match="changed distribution notice"):
        verify_fixture(verifier, outer)
    forged = json.loads(outer["assets/licenses/inventory.json"])
    forged["license_files"][0]["sha256"] = digest(outer["assets/licenses/fixture.txt"])
    outer["assets/licenses/inventory.json"] = json.dumps(forged).encode()
    with pytest.raises(ValueError, match="changed license inventory"):
        verify_fixture(verifier, outer)


def test_rust_crate_mapping_and_notices_fail_closed(tmp_path, monkeypatch):
    verifier, assets, outer = license_fixture(tmp_path, monkeypatch)
    manifest = json.loads((assets / "inventory.json").read_text(encoding="utf-8"))
    manifest["rust_crates"][0]["license_files"] = ["assets/licenses/missing.txt"]
    payload = json.dumps(manifest).encode()
    (assets / "inventory.json").write_bytes(payload)
    outer["assets/licenses/inventory.json"] = payload
    with pytest.raises(ValueError, match="incomplete Rust crate license mapping"):
        verify_fixture(verifier, outer)
    manifest["rust_crates"] = []
    payload = json.dumps(manifest).encode()
    (assets / "inventory.json").write_bytes(payload)
    outer["assets/licenses/inventory.json"] = payload
    with pytest.raises(ValueError, match="missing Rust crate license mapping"):
        verify_fixture(verifier, outer)


def test_runtime_bytes_and_unreviewed_native_files_fail_closed(tmp_path, monkeypatch):
    verifier, _assets, outer = license_fixture(tmp_path, monkeypatch)
    old_pinned = outer["lib/arm64-v8a/fixture-pinned.so"]
    outer["lib/arm64-v8a/fixture-pinned.so"] = b"\x7fELF upgraded runtime"
    with pytest.raises(ValueError, match="changed distribution notice/runtime file"):
        verify_fixture(verifier, outer)
    outer["lib/arm64-v8a/fixture-pinned.so"] = old_pinned

    old_built = outer["lib/arm64-v8a/libswu_android_ffi.so"]
    outer["lib/arm64-v8a/libswu_android_ffi.so"] = make_elf64(align=4096)
    with pytest.raises(ValueError, match="16 KB aligned"):
        verify_fixture(verifier, outer)
    outer["lib/arm64-v8a/libswu_android_ffi.so"] = old_built

    outer["lib/x86_64/added.so"] = make_elf64()
    with pytest.raises(ValueError, match="native distribution set"):
        verify_fixture(verifier, outer)


def test_missing_inventory_and_unreviewed_license_assets_fail_closed(tmp_path, monkeypatch):
    verifier, _assets, outer = license_fixture(tmp_path, monkeypatch)
    outer["assets/licenses/extra.txt"] = b"unreviewed notice"
    with pytest.raises(ValueError, match="license asset set"):
        verify_fixture(verifier, outer)
    del outer["assets/licenses/inventory.json"]
    with pytest.raises(ValueError, match="missing or changed license inventory"):
        verify_fixture(verifier, outer)


def test_reviewed_assets_keep_original_project_and_runtime_license_text():
    manifest = json.loads((ASSETS / "inventory.json").read_text(encoding="utf-8"))
    paths = [item["path"] for item in manifest["license_files"]]
    assert paths == sorted(set(paths))
    actual = {"assets/licenses/" + path.relative_to(ASSETS).as_posix() for path in ASSETS.rglob("*") if path.is_file()}
    assert actual == set(paths) | {"assets/licenses/inventory.json"}
    for item in manifest["license_files"]:
        data = (ROOT / "android/app/src/main" / item["path"]).read_bytes()
        assert digest(data) == item["sha256"]
        assert item["source"].startswith(("https://", "repository:"))

    assert (ASSETS / "SWUCheckin-LICENSE.txt").read_bytes() == (ROOT / "LICENSE").read_bytes()
    assert "Mozilla Public License Version 2.0" in (ASSETS / "UniFFI-MPL-2.0.txt").read_text(encoding="utf-8")
    assert "Java Native Access (JNA)" in (ASSETS / "JNA-NOTICE.txt").read_text(encoding="utf-8")
    assert "Apache License" in (ASSETS / "Apache-2.0.txt").read_text(encoding="utf-8")
    assert "libffi" in (ASSETS / "libffi-LICENSE.txt").read_text(encoding="utf-8")
    ndk_notice = (ASSETS / "NDK-28-LLVM-NOTICE.txt").read_text(encoding="utf-8")
    assert "Apache License v2.0 with LLVM Exceptions" in ndk_notice

    expected_crates = set()
    for target in ("aarch64-linux-android", "x86_64-linux-android"):
        tree = subprocess.check_output(
            [
                "cargo",
                "tree",
                "--manifest-path",
                str(ROOT / "Cargo.toml"),
                "--locked",
                "--offline",
                "-p",
                "swu-android-ffi",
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
                expected_crates.add((name, ver.removeprefix("v")))

    actual_crates = {(item["name"], item["version"]) for item in manifest["rust_crates"]}
    assert actual_crates == expected_crates
    assert not any(name in {"swu-ocr", "ort", "ort-sys", "slint"} for name, _ in actual_crates)
    for item in manifest["rust_crates"]:
        assert item["license_files"]
        assert set(item["license_files"]) <= set(paths)

    coordinates = {item["coordinate"] for item in manifest["maven_components"]}
    assert "net.java.dev.jna:jna:5.17.0" in coordinates
    native_paths = {item["path"] for item in manifest["native_files"]}
    assert native_paths == {
        "lib/arm64-v8a/libandroidx.graphics.path.so",
        "lib/arm64-v8a/libjnidispatch.so",
        "lib/arm64-v8a/libswu_android_ffi.so",
        "lib/x86_64/libandroidx.graphics.path.so",
        "lib/x86_64/libjnidispatch.so",
        "lib/x86_64/libswu_android_ffi.so",
    }


def test_gradle_inventory_checks_resolved_versions_and_excludes_constraints(tmp_path, monkeypatch):
    verifier = load_script("maven_inventory", "packaging/android/verify_maven_inventory.py")
    inventory = tmp_path / "inventory.json"
    inventory.write_text(json.dumps({"maven_components": [{"coordinate": "example:runtime:2.0"}]}))
    monkeypatch.setattr(verifier, "INVENTORY", inventory)
    report = "releaseRuntimeClasspath\n+--- example:runtime:1.0 -> 2.0\n+--- example:unused:3.0 (c)\nBUILD SUCCESSFUL\n"
    assert verifier.verify(report) == 1
    with pytest.raises(ValueError, match="unreviewed Maven"):
        verifier.verify(report.replace("-> 2.0", "-> 2.1"))
    with pytest.raises(ValueError, match="incomplete"):
        verifier.verify(report.replace("BUILD SUCCESSFUL", "BUILD FAILED"))
