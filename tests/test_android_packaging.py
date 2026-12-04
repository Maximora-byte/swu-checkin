"""Static/offline safeguards; never substitutes for actual Android device tests."""

import importlib.util
import json
import struct
import subprocess
import tomllib
from io import BytesIO
from pathlib import Path
from xml.etree import ElementTree
from zipfile import ZipFile

import pytest

ROOT = Path(__file__).resolve().parents[1]


def load_script(name, relative):
    spec = importlib.util.spec_from_file_location(name, ROOT / relative)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def make_elf64(*, align=16384):
    data = bytearray(120)
    data[:6] = b"\x7fELF\x02\x01"
    struct.pack_into("<Q", data, 32, 64)
    struct.pack_into("<HH", data, 54, 56, 1)
    struct.pack_into("<IIQQQQQQ", data, 64, 1, 5, 0, 0, 0, 1, 1, align)
    return bytes(data)


@pytest.fixture(scope="module")
def android_ffi(tmp_path_factory):
    client_tests = load_script("android_client_helper", "tests/test_android_client.py")
    return client_tests.load_swu_android_ffi(tmp_path_factory)


def test_android_manifest_has_only_internet_and_no_backup():
    manifest = ElementTree.parse(ROOT / "android/app/src/main/AndroidManifest.xml").getroot()
    ns = "{http://schemas.android.com/apk/res/android}"
    assert [item.attrib[ns + "name"] for item in manifest.findall("uses-permission")] == ["android.permission.INTERNET"]
    app = manifest.find("application")
    assert app is not None
    assert app.attrib[ns + "allowBackup"] == "false"
    assert app.attrib[ns + "usesCleartextTraffic"] == "false"
    assert not app.findall("receiver")
    assert not app.findall("service")


def test_android_rust_ffi_dependencies_and_gradle_config_exclude_ocr_and_chaquopy():
    ffi_manifest = tomllib.loads((ROOT / "crates/swu-android-ffi/Cargo.toml").read_text(encoding="utf-8"))
    deps = set(ffi_manifest["dependencies"])
    assert {"swu-core", "swu-platform", "uniffi", "reqwest", "sha2"} <= deps
    assert not deps.intersection({"swu-ocr", "ort", "ort-sys", "slint"})
    assert ffi_manifest["dependencies"]["uniffi"]["version"] == "=0.29.5"
    assert ffi_manifest["lib"]["crate-type"] == ["cdylib", "rlib"]
    assert ffi_manifest["features"] == {"synthetic-test": []}

    tree = subprocess.check_output(
        [
            "cargo",
            "tree",
            "--manifest-path",
            str(ROOT / "Cargo.toml"),
            "--locked",
            "-p",
            "swu-android-ffi",
            "--all-features",
            "--target",
            "all",
            "--edges",
            "normal,build",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ],
        cwd=ROOT,
        text=True,
        encoding="utf-8",
    )
    resolved = {line.split()[0] for line in tree.splitlines() if line.strip()}
    assert {"swu-core", "swu-platform", "uniffi"} <= resolved
    assert not any(
        name in {"swu-ocr", "ort", "ort-sys", "slint"} or name.startswith(("slint-", "i-slint-")) for name in resolved
    )

    gradle = (ROOT / "android/app/build.gradle.kts").read_text(encoding="utf-8")
    assert "chaquopy" not in gradle.lower()
    assert "net.java.dev.jna:jna:5.17.0@aar" in gradle
    assert "isMinifyEnabled = true" in gradle
    assert "proguard-rules.pro" in gradle
    assert not (ROOT / "android/requirements-android.txt").exists()


def test_apk_inspector_rejects_wrong_runtime_abi_or_ocr(tmp_path):
    inspect = load_script("apk_inspector", "scripts/android/verify_apk.py").inspect_apk
    elf = make_elf64()

    apk = tmp_path / "app.apk"
    with ZipFile(apk, "w") as archive:
        archive.writestr("lib/arm64-v8a/libswu_android_ffi.so", elf)
    with pytest.raises(ValueError, match="two 64-bit"):
        inspect(apk)

    with ZipFile(apk, "a") as archive:
        archive.writestr("lib/x86_64/libswu_android_ffi.so", elf)
    with pytest.raises(ValueError, match="missing JNA dispatch library"):
        inspect(apk)

    with ZipFile(apk, "a") as archive:
        archive.writestr("lib/arm64-v8a/libjnidispatch.so", elf)
        archive.writestr("lib/x86_64/libjnidispatch.so", elf)
    with pytest.raises(ValueError, match="license inventory"):
        inspect(apk)

    legacy = tmp_path / "legacy-python.apk"
    with ZipFile(legacy, "w") as archive:
        archive.writestr("lib/arm64-v8a/libpython3.13.so", elf)
    with pytest.raises(ValueError, match="legacy Python or Chaquopy"):
        inspect(legacy)

    with ZipFile(apk, "a") as archive:
        archive.writestr("assets/onnxruntime.so", elf)
    with pytest.raises(ValueError, match="OCR"):
        inspect(apk)


def test_offline_probe_runs_native_core_without_school_requests(android_ffi, tmp_path):
    report = json.loads(android_ffi.run_environment_probe(str(tmp_path), False))
    assert report["core_ready"] is True
    assert report["ocr_not_loaded"] is True
    assert report["timezone"] is True
    assert report["private_storage"] is True
    assert report["formal_lock_contention"] is True
    assert report["formal_lock_released"] is True
    assert report["tls_verification"] is True
    assert report["https"] == "not_run"
    assert report["passed"] is True
    assert str(tmp_path) not in json.dumps(report)


def test_probe_rejects_relative_directory(android_ffi):
    report = json.loads(android_ffi.run_environment_probe("relative-path", False))
    assert report["passed"] is False
    assert report["unexpected_failure"] is True
    assert "relative-path" not in json.dumps(report)


def test_apk_inspector_checks_nested_archives_and_native_alignment(tmp_path):
    inspect = load_script("apk_inspector_nested", "scripts/android/verify_apk.py").inspect_apk
    elf_ok = make_elf64(align=16384)
    elf_bad = make_elf64(align=4096)

    packages = BytesIO()
    with ZipFile(packages, "w") as archive:
        archive.writestr("PIL/__init__.pyc", b"fixture")
    apk = tmp_path / "ocr-nested.apk"
    with ZipFile(apk, "w") as archive:
        for abi in ("arm64-v8a", "x86_64"):
            archive.writestr(f"lib/{abi}/libswu_android_ffi.so", elf_ok)
            archive.writestr(f"lib/{abi}/libjnidispatch.so", elf_ok)
        archive.writestr("assets/extra-bundle.zip", packages.getvalue())
    with pytest.raises(ValueError, match="OCR"):
        inspect(apk)

    apk_imy = tmp_path / "chaquopy.apk"
    with ZipFile(apk_imy, "w") as archive:
        for abi in ("arm64-v8a", "x86_64"):
            archive.writestr(f"lib/{abi}/libswu_android_ffi.so", elf_ok)
            archive.writestr(f"lib/{abi}/libjnidispatch.so", elf_ok)
        archive.writestr("assets/requirements-common.imy", b"fixture")
    with pytest.raises(ValueError, match="legacy Python or Chaquopy"):
        inspect(apk_imy)

    apk_4k = tmp_path / "unaligned.apk"
    with ZipFile(apk_4k, "w") as archive:
        archive.writestr("lib/arm64-v8a/libswu_android_ffi.so", elf_bad)
        archive.writestr("lib/arm64-v8a/libjnidispatch.so", elf_ok)
        archive.writestr("lib/x86_64/libswu_android_ffi.so", elf_ok)
        archive.writestr("lib/x86_64/libjnidispatch.so", elf_ok)
    with pytest.raises(ValueError, match="16 KB aligned"):
        inspect(apk_4k)


def successful_instrumentation_report(verifier):
    records = []
    for cls, method in sorted(verifier.EXPECTED_TESTS):
        records.extend(
            [
                f"INSTRUMENTATION_STATUS: class={cls}",
                f"INSTRUMENTATION_STATUS: test={method}",
                "INSTRUMENTATION_STATUS_CODE: 0",
            ]
        )
    return "\n".join(records) + f"\nOK ({len(verifier.EXPECTED_TESTS)} tests)\nINSTRUMENTATION_CODE: -1\n"


@pytest.mark.parametrize(
    "report",
    [
        "",
        "OK (0 tests)",
        "OK (2 tests)",
        "OK (3 tests)\nFAILURES!!!",
        "INSTRUMENTATION_FAILED: crash",
        "OK (3 tests)",
        "OK (3 tests)\nINSTRUMENTATION_CODE: 0",
    ],
)
def test_instrumentation_report_fails_closed(report):
    verifier = load_script("instrumentation_verifier", "scripts/android/verify_instrumentation.py")
    with pytest.raises(ValueError):
        verifier.verify(report)


def test_instrumentation_report_accepts_all_tests():
    verifier = load_script("instrumentation_verifier", "scripts/android/verify_instrumentation.py")
    assert verifier.verify(successful_instrumentation_report(verifier)) == len(verifier.EXPECTED_TESTS)
    feasibility_kt = (
        ROOT / "android/app/src/androidTest/java/io/github/maximorabyte/swucheckin/RuntimeFeasibilityTest.kt"
    ).read_text(encoding="utf-8")
    for method in ("nativeCoreStorageTimezoneAndLock", "verifiedPublicHttpsFromNativeCore"):
        assert ("io.github.maximorabyte.swucheckin.RuntimeFeasibilityTest", method) in verifier.EXPECTED_TESTS
        assert ("io.github.maximorabyte.swucheckin.RuntimeFeasibilityTest", method) in verifier.RELEASE_EXPECTED_TESTS
        assert f"fun {method}(" in feasibility_kt


def test_instrumentation_report_rejects_wrong_identity_or_skipped_test():
    verifier = load_script("instrumentation_verifier", "scripts/android/verify_instrumentation.py")
    report = successful_instrumentation_report(verifier)
    for changed in [
        report.replace("lockIsSharedAndProcessDeathReleasesIt", "unrelatedTest"),
        report.replace("STATUS_CODE: 0", "STATUS_CODE: -3", 1),
        report.replace("INSTRUMENTATION_CODE: -1", "INSTRUMENTATION_CODE: 0"),
        report + "INSTRUMENTATION_CODE: -1\n",
    ]:
        with pytest.raises(ValueError):
            verifier.verify(changed)


def test_debug_lock_service_is_private_and_separate_process():
    manifest = ElementTree.parse(ROOT / "android/app/src/debug/AndroidManifest.xml").getroot()
    ns = "{http://schemas.android.com/apk/res/android}"
    (service,) = manifest.find("application").findall("service")
    assert service.attrib[ns + "exported"] == "false"
    assert service.attrib[ns + "process"] == ":lockprobe"
    assert service.attrib[ns + "name"] == ".LockProbeService"
    assert not service.findall("intent-filter")


def test_ui_readiness_rejects_splash_wrong_package_and_disabled_controls():
    verifier = load_script("ui_verifier", "scripts/android/verify_ui.py")
    root = ElementTree.Element("hierarchy")
    for text in verifier.REQUIRED_TEXT:
        ElementTree.SubElement(root, "node", text=text, package=verifier.APP_ID, enabled="true")
    complete = ElementTree.tostring(root, encoding="unicode")
    verifier.verify(complete)
    for invalid in (
        "<hierarchy />",
        complete.replace(verifier.APP_ID, "android.splash"),
        complete.replace('enabled="true"', 'enabled="false"', 1),
    ):
        with pytest.raises(ValueError, match="not ready"):
            verifier.verify(invalid)
