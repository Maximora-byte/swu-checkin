"""Build reproducible, non-default native CLI distributions from a locked tree."""

import argparse
import gzip
import hashlib
import io
import json
import os
import re
import subprocess
import tarfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TARGETS = {
    "linux-x64": "x86_64-unknown-linux-gnu",
    "linux-arm64": "aarch64-unknown-linux-gnu",
    "windows-x64": "x86_64-pc-windows-msvc",
}


def command(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True, encoding="utf-8").strip()


def encoded(value):
    return (json.dumps(value, ensure_ascii=False, indent=2, sort_keys=True) + "\n").encode()


def digest(data):
    return hashlib.sha256(data).hexdigest()


def highest_glibc(path):
    output = command("readelf", "--version-info", "-W", str(path))
    versions = [tuple(map(int, item.split("."))) for item in re.findall(r"\bGLIBC_(\d+(?:\.\d+)+)\b", output)]
    if not versions:
        raise ValueError("ELF contains no GLIBC symbol version information")
    return max(versions)


def notices(target, files):
    graph = command(
        "cargo",
        "tree",
        "--locked",
        "-p",
        "swu-cli",
        "--no-default-features",
        "--target",
        target,
        "--edges",
        "normal",
        "--prefix",
        "none",
        "--format",
        "{p}",
    )
    linked = {tuple(line.split()[:2]) for line in graph.splitlines() if line.strip()}
    meta = json.loads(command("cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target))
    packages = []
    for pkg in sorted(meta["packages"], key=lambda p: p["id"]):
        key = (pkg["name"], "v" + pkg["version"])
        if key not in linked:
            continue
        if pkg["source"] is None:
            paths = ["LICENSE"]
        else:
            folder = Path(pkg["manifest_path"]).parent
            docs = set()
            for child in folder.iterdir():
                if child.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE")):
                    docs.update(child.rglob("*") if child.is_dir() else [child])
            if pkg["license_file"]:
                docs.add(folder / pkg["license_file"])
            paths = []
            for doc in sorted(p for p in docs if p.is_file()):
                rel = doc.resolve().relative_to(folder.resolve()).as_posix()
                path = f"licenses/{pkg['name']}-{pkg['version']}/{rel}"
                files[path] = doc.read_bytes()
                paths.append(path)
            if not paths:
                raise RuntimeError("missing upstream license text for " + pkg["name"])
        packages.append(
            {
                "name": pkg["name"],
                "version": pkg["version"],
                "license": pkg["license"] or "LicenseRef-MatchAll",
                "files": {p: digest(files[p]) for p in paths},
            }
        )
    if len(packages) != len(linked):
        raise RuntimeError("could not resolve every runtime dependency")
    return packages


def archive(path, files, linux):
    if linux:
        with path.open("wb") as raw, gzip.GzipFile(fileobj=raw, mode="wb", filename="", mtime=0, compresslevel=9) as gz:
            with tarfile.open(fileobj=gz, mode="w", format=tarfile.PAX_FORMAT) as tar:
                for name, data in sorted(files.items()):
                    entry = tarfile.TarInfo(name)
                    entry.mode = 0o755 if name.startswith("bin/") else 0o644
                    entry.size = len(data)
                    tar.addfile(entry, io.BytesIO(data))
                alias = tarfile.TarInfo("bin/swu-checkin-notify")
                alias.type = tarfile.SYMTYPE
                alias.mode = 0o777
                alias.linkname = "swu-checkin"
                tar.addfile(alias)
    else:
        with zipfile.ZipFile(path, "w") as z:
            for name, data in sorted(files.items()):
                entry = zipfile.ZipInfo(name)
                entry.create_system = 3
                entry.external_attr = (0o100755 if name.startswith("bin/") else 0o100644) << 16
                z.writestr(entry, data, compress_type=zipfile.ZIP_DEFLATED, compresslevel=9)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--platform", choices=TARGETS, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    linux = args.platform.startswith("linux")
    target = TARGETS[args.platform]
    if command("git", "status", "--porcelain", "--untracked-files=normal"):
        raise SystemExit("use a clean source checkout")
    flags = [
        f"--remap-path-prefix={ROOT}=workspace",
        f"--remap-path-prefix={Path(os.environ.get('CARGO_HOME', Path.home() / '.cargo'))}=cargo-home",
    ]
    if not linux:
        flags.append("-Clink-arg=/Brepro")
    build_env = {**os.environ, "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(flags)}
    subprocess.run(
        [
            "cargo",
            "zigbuild" if linux else "build",
            "--release",
            "--locked",
            "--no-default-features",
            "-p",
            "swu-cli",
            "--target",
            target + (".2.28" if linux else ""),
        ],
        cwd=ROOT,
        env=build_env,
        check=True,
    )
    target_dir = Path(
        json.loads(command("cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"))["target_directory"]
    )
    name = "swu-checkin" + ("" if linux else ".exe")
    binary = target_dir / target / "release" / name
    glibc = highest_glibc(binary) if linux else None
    if glibc and glibc > (2, 28):
        raise SystemExit("binary exceeds the GLIBC_2.28 ceiling")
    files = {"bin/" + name: binary.read_bytes(), "LICENSE": (ROOT / "LICENSE").read_bytes()}
    if any(marker in files["bin/" + name] for marker in [b"SWU_CONTRACT_URL", b"contract-offline-version"]):
        raise SystemExit("release binary contains contract test hooks")
    if linux:
        for unit in sorted((ROOT / "deploy/systemd-rust").iterdir()):
            if unit.suffix not in {".service", ".timer"}:
                continue
            files["deploy/systemd/" + unit.name] = unit.read_bytes()
    files["LICENSE-INVENTORY.json"] = encoded(notices(target, files))
    build = {
        "commit": command("git", "rev-parse", "HEAD"),
        "target": target,
        "ocr": False,
        "rustc": command("rustc", "-V"),
        "profile": "release",
        "maximum_glibc": ".".join(map(str, glibc)) if glibc else None,
    }
    files["BUILD-INFO.json"] = encoded(build)
    files["SHA256SUMS.txt"] = "".join(f"{digest(data)}  {path}\n" for path, data in sorted(files.items())).encode()
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    path = out / (
        "swu-checkin-" + build["commit"][:12] + "-" + args.platform + "-no-ocr" + (".tar.gz" if linux else ".zip")
    )
    archive(path, files, linux)
    data = path.read_bytes()
    print(
        encoded(
            {
                **build,
                "archive": path.name,
                "archive_bytes": len(data),
                "archive_sha256": digest(data),
                "unpacked_regular_bytes": sum(map(len, files.values())),
                "binary_bytes": binary.stat().st_size,
                "binary_sha256": digest(files["bin/" + name]),
            }
        ).decode(),
        end="",
    )
    if len(data) > 6 * 1024**2:
        raise SystemExit("no-OCR package exceeds 6 MiB")


if __name__ == "__main__":
    main()
