"""Build and measure the opt-in Android UniFFI spike. See the module README."""

import argparse
import hashlib
import json
import os
import platform
import subprocess
import tempfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
MODULE = ROOT / "android/uniffi-spike"
GENERATED = MODULE / "build/generated/uniffi"
OUTPUT = MODULE / "build/outputs/apk"
EVIDENCE = MODULE / "build/reports/spike"
ABIS = ("arm64-v8a", "x86_64")
RUST = ["cargo", "+1.89.0"]
LIB = "libswu_android_ffi.so"


def run(*args, env=None):
    subprocess.run(args, check=True, cwd=ROOT, env=env)


def output(*args):
    return subprocess.check_output(args, cwd=ROOT, encoding="utf-8", errors="replace").strip()


def sdk():
    return Path(os.environ["ANDROID_HOME"])


def ndk():
    return Path(os.environ.get("ANDROID_NDK_HOME", sdk() / "ndk/28.2.13676358"))


def build():
    env = dict(os.environ, ANDROID_NDK_HOME=str(ndk()))
    for target in ("AARCH64", "X86_64"):
        env[f"CARGO_TARGET_{target}_LINUX_ANDROID_RUSTFLAGS"] = "-C link-arg=-Wl,-z,max-page-size=16384"
    run(
        *RUST,
        "ndk",
        "--platform",
        "24",
        "-t",
        ABIS[0],
        "-t",
        ABIS[1],
        "-o",
        str(GENERATED / "jniLibs"),
        "build",
        "--release",
        "--locked",
        "-p",
        "swu-android-ffi",
        env=env,
    )
    # The shipped ELF is stripped. Generate from the same source's unstripped host library.
    run(*RUST, "build", "--locked", "-p", "swu-android-ffi")
    metadata = json.loads(output(*RUST, "metadata", "--no-deps", "--format-version", "1", "--locked"))
    filename = {"Windows": "swu_android_ffi.dll", "Linux": LIB, "Darwin": "libswu_android_ffi.dylib"}[platform.system()]
    host = Path(metadata["target_directory"]) / "debug" / filename
    run(
        *RUST,
        "run",
        "--locked",
        "--manifest-path",
        str(MODULE / "bindgen/Cargo.toml"),
        "--",
        "generate",
        "--library",
        str(host),
        "--language",
        "kotlin",
        "--config",
        "crates/swu-android-ffi/uniffi.toml",
        "--out-dir",
        str(GENERATED / "kotlin"),
        "--no-format",
    )
    if not (GENERATED / "kotlin/io/github/maximorabyte/swucheckin/spike/bindings/swu_android_ffi.kt").is_file():
        raise ValueError("Kotlin bindings missing")
    wrapper = ROOT / "android" / ("gradlew.bat" if os.name == "nt" else "gradlew")
    run(
        str(wrapper),
        "-p",
        "android",
        "-PuniffiSpike=true",
        ":uniffi-spike:assembleDebug",
        ":uniffi-spike:assembleDebugAndroidTest",
    )


def inspect_apks():
    EVIDENCE.mkdir(parents=True, exist_ok=True)
    exe = ".exe" if os.name == "nt" else ""
    (readelf,) = (ndk() / "toolchains/llvm/prebuilt").glob(f"*/bin/llvm-readelf{exe}")
    manifests = json.loads((OUTPUT / "debug/output-metadata.json").read_text(encoding="utf-8"))
    records = {}
    so_hashes = {}
    for element in manifests["elements"]:
        abi = element["filters"][0]["value"] if element["filters"] else "universal"
        apk = OUTPUT / "debug" / element["outputFile"]
        permissions = output(str(sdk() / "build-tools/35.0.0" / f"aapt{exe}"), "dump", "permissions", str(apk))
        if "android.permission.INTERNET" in permissions:
            raise ValueError("The spike must remain offline")
        size = apk.stat().st_size
        wanted = set(ABIS) if abi == "universal" else {abi}
        if abi in records or (abi != "universal" and (abi not in ABIS or size > 15 * 1024**2)):
            raise ValueError(f"Unexpected ABI or size: {abi}")
        run(str(sdk() / "build-tools/35.0.0" / f"zipalign{exe}"), "-c", "-P", "16", "4", str(apk))
        libraries = {}
        with zipfile.ZipFile(apk) as archive, tempfile.TemporaryDirectory() as directory:
            names = archive.namelist()
            if any(any(word in n.lower() for word in ("chaquopy", "libpython", "onnxruntime", ".onnx")) for n in names):
                raise ValueError("Unexpected runtime in prototype APK")
            if {p.split("/")[1] for p in names if p.startswith("lib/")} != wanted:
                raise ValueError(f"Wrong ABI set in {apk.name}")
            for arch in sorted(wanted):
                entry = f"lib/{arch}/{LIB}"
                data = archive.read(entry)
                digest = hashlib.sha256(data).hexdigest()
                if so_hashes.setdefault(arch, digest) != digest:
                    raise ValueError(f"ELF differs between split and universal: {arch}")
                file = Path(directory) / LIB
                file.write_bytes(data)
                header = output(str(readelf), "-h", str(file))
                machine = "AArch64" if arch == "arm64-v8a" else "X86-64"
                if machine.lower() not in header.lower():
                    raise ValueError(f"Wrong ELF machine: {arch}")
                segments = output(str(readelf), "-lW", str(file))
                (EVIDENCE / f"{arch}-readelf.txt").write_text(segments + "\n", encoding="utf-8")
                aligns = [
                    int(line.split()[-1], 16) for line in segments.splitlines() if line.lstrip().startswith("LOAD ")
                ]
                if not aligns or min(aligns) < 0x4000:
                    raise ValueError(f"Invalid ELF LOAD alignment: {arch}")
                libraries[arch] = {"entry": entry, "bytes": len(data), "sha256": digest, "load_align": aligns}
        records[abi] = {
            "apk": apk.name,
            "bytes": size,
            "sha256": hashlib.sha256(apk.read_bytes()).hexdigest(),
            "libraries": libraries,
        }
    if set(records) != {*ABIS, "universal"}:
        raise ValueError("All three APK variants are required")
    report = {"revision": output("git", "rev-parse", "HEAD"), "variants": records}
    (EVIDENCE / "apk-evidence.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(report, indent=2))


def instrument(serial):
    EVIDENCE.mkdir(parents=True, exist_ok=True)
    adb = [str(sdk() / "platform-tools" / ("adb.exe" if os.name == "nt" else "adb")), "-s", serial]
    abi = output(*adb, "shell", "getprop", "ro.product.cpu.abi")
    if abi not in ABIS or output(*adb, "shell", "getconf", "PAGESIZE") != "16384":
        raise ValueError("Supply an Android device with a supported ABI and 16 KiB pages")
    (apk,) = (OUTPUT / "debug").glob(f"*-{abi}-debug.apk")
    (tests,) = (OUTPUT / "androidTest/debug").glob("*.apk")
    run(*adb, "install", "-r", str(apk))
    run(*adb, "install", "-r", str(tests))
    name = "io.github.maximorabyte.swucheckin.spike.test/androidx.test.runner.AndroidJUnitRunner"
    result = output(*adb, "shell", "am", "instrument", "-w", "-r", name)
    if "OK (1 test)" not in result or "INSTRUMENTATION_CODE: -1" not in result:
        raise RuntimeError(result)
    expected = f"probe=ok kotlin_callback=ok abi={abi} page_bytes=16384"
    if f"INSTRUMENTATION_STATUS: swu_callback={expected}" not in result:
        raise RuntimeError("Missing callback result")
    text = (
        f"APK {apk.name} sha256={hashlib.sha256(apk.read_bytes()).hexdigest()}\n"
        f"Android SDK {output(*adb, 'shell', 'getprop', 'ro.build.version.sdk')}\n{expected}\n{result}\n"
    )
    (EVIDENCE / "instrumentation.txt").write_text(text, encoding="utf-8")
    print(text)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("build", "verify", "instrument"))
    parser.add_argument("--serial")
    args = parser.parse_args()
    if args.operation == "build":
        build()
    elif args.operation == "verify":
        inspect_apks()
    elif args.serial:
        instrument(args.serial)
    else:
        parser.error("instrument requires --serial")
