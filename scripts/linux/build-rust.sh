#!/usr/bin/env bash
set -euo pipefail

# Build reproducible, low-glibc (GLIBC_<=2.28) Linux CLI release packages.

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "${SCRIPT_DIR}/../.." && pwd)"

WITH_OCR=0
ARCH="$(uname -m)"
OUTPUT_DIR="${REPO_ROOT}/dist/linux"
ORT_NUPKG="${SWU_ORT_NUPKG:-}"
ORT_LIB_PATH="${SWU_ORT_LIB_PATH:-}"
OCR_DIR="${SWU_OCR_DIR:-}"

usage() {
  cat <<'EOF'
Usage: scripts/linux/build-rust.sh [OPTIONS]

Options:
  --no-ocr              Build zero-OCR package (default, <= 6 MiB budget)
  --with-ocr            Build OCR-enabled package (<= 25 MiB budget)
  --arch <ARCH>         Target architecture: x86_64 or aarch64 (default: host uname -m)
  --output <DIR>        Output directory for archive, SHA256SUMS.txt, and METRICS.json
  --ort-nupkg <PATH>    Path to pinned Microsoft.ML.OnnxRuntime NuGet package
  --ort-lib <PATH>      Path to pre-extracted libonnxruntime.so (verified against ort-manifest.json)
  --ocr-dir <PATH>      Path to OCR model/charset directory (for --with-ocr)
  -h, --help            Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --no-ocr)
      WITH_OCR=0
      shift
      ;;
    --with-ocr)
      WITH_OCR=1
      shift
      ;;
    --arch)
      [[ $# -ge 2 ]] || { echo "--arch requires a value" >&2; exit 2; }
      ARCH="$2"
      shift 2
      ;;
    --output)
      [[ $# -ge 2 ]] || { echo "--output requires a value" >&2; exit 2; }
      OUTPUT_DIR="$2"
      shift 2
      ;;
    --ort-nupkg)
      [[ $# -ge 2 ]] || { echo "--ort-nupkg requires a value" >&2; exit 2; }
      ORT_NUPKG="$2"
      shift 2
      ;;
    --ort-lib)
      [[ $# -ge 2 ]] || { echo "--ort-lib requires a value" >&2; exit 2; }
      ORT_LIB_PATH="$2"
      shift 2
      ;;
    --ocr-dir)
      [[ $# -ge 2 ]] || { echo "--ocr-dir requires a value" >&2; exit 2; }
      OCR_DIR="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

case "$ARCH" in
  x86_64|amd64|linux-x64)
    ARCH="x86_64"
    RUST_TARGET="x86_64-unknown-linux-gnu"
    ZIG_TARGET="x86_64-unknown-linux-gnu.2.28"
    ORT_KEY="linux-x64"
    ;;
  aarch64|arm64|linux-arm64)
    ARCH="aarch64"
    RUST_TARGET="aarch64-unknown-linux-gnu"
    ZIG_TARGET="aarch64-unknown-linux-gnu.2.28"
    ORT_KEY="linux-arm64"
    ;;
  *)
    echo "Unsupported architecture: ${ARCH} (expected x86_64 or aarch64)" >&2
    exit 2
    ;;
esac

for tool in cargo readelf python3; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "Required tool not found: ${tool}" >&2
    exit 1
  fi
done

if ! cargo zigbuild --help >/dev/null 2>&1; then
  echo "cargo-zigbuild is required to target ${ZIG_TARGET}" >&2
  exit 1
fi

if [[ "$WITH_OCR" -eq 1 ]]; then
  HAS_OCR_FEATURE="$(python3 - "$REPO_ROOT/crates/swu-cli/Cargo.toml" <<'PY'
import sys, tomllib
from pathlib import Path
data = tomllib.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
print("1" if "ocr" in data.get("features", {}) else "0")
PY
)"
  if [[ "$HAS_OCR_FEATURE" != "1" ]]; then
    echo "crates/swu-cli/Cargo.toml does not define the 'ocr' feature yet (expected in Stage 2 OCR integration)." >&2
    exit 1
  fi
  BUILD_FEATURE_FLAGS=(--no-default-features --features ocr)
  OCR_TAG="with-ocr"
  BUDGET_BYTES=$((25 * 1024 * 1024))
else
  BUILD_FEATURE_FLAGS=(--no-default-features)
  OCR_TAG="no-ocr"
  BUDGET_BYTES=$((6 * 1024 * 1024))
fi

CARGO_HOME_DIR="${CARGO_HOME:-$HOME/.cargo}"
RUSTFLAGS_ENCODED="$(printf '%s\x1f%s\x1f%s' \
  "--remap-path-prefix=${REPO_ROOT}=workspace" \
  "--remap-path-prefix=${CARGO_HOME_DIR}=cargo-home" \
  '-Clink-arg=-Wl,-rpath,$ORIGIN/../lib')"

(
  cd "$REPO_ROOT"
  CARGO_ENCODED_RUSTFLAGS="$RUSTFLAGS_ENCODED" \
    cargo zigbuild --release --locked "${BUILD_FEATURE_FLAGS[@]}" -p swu-cli --target "$ZIG_TARGET"
)

TARGET_DIR="$(python3 - "$REPO_ROOT" <<'PY'
import json, subprocess, sys
out = subprocess.check_output(
    ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
    cwd=sys.argv[1],
    text=True,
)
print(json.loads(out)["target_directory"])
PY
)"

BINARY_PATH="${TARGET_DIR}/${RUST_TARGET}/release/swu-checkin"
if [[ ! -f "$BINARY_PATH" ]]; then
  echo "Built binary not found: ${BINARY_PATH}" >&2
  exit 1
fi

MAX_GLIBC="$(python3 - "$BINARY_PATH" <<'PY'
import re, subprocess, sys
out = subprocess.check_output(["readelf", "--version-info", "-W", sys.argv[1]], text=True)
versions = [tuple(map(int, v.split("."))) for v in re.findall(r"\bGLIBC_(\d+(?:\.\d+)+)\b", out)]
if not versions:
    raise SystemExit("ELF contains no GLIBC symbol version information")
top = max(versions)
if top > (2, 28):
    raise SystemExit(f"Binary exceeds GLIBC_2.28 ceiling: GLIBC_{'.'.join(map(str, top))}")
print(".".join(map(str, top)))
PY
)"

python3 - "$BINARY_PATH" <<'PY'
import subprocess, sys
from pathlib import Path
binary = Path(sys.argv[1])
data = binary.read_bytes()
for marker in (b"SWU_CONTRACT_URL", b"contract-offline-version"):
    if marker in data:
        raise SystemExit(f"Release binary contains contract test marker: {marker.decode()}")
dynamic = subprocess.check_output(["readelf", "-d", str(binary)], text=True)
if "$ORIGIN/../lib" not in dynamic:
    raise SystemExit("Release binary does not embed RPATH/RUNPATH '$ORIGIN/../lib'")
PY

STAGE_DIR="$(mktemp -d)"
cleanup() {
  rm -rf -- "$STAGE_DIR"
}
trap cleanup EXIT

mkdir -p "$STAGE_DIR/bin" "$STAGE_DIR/deploy/systemd"
cp "$BINARY_PATH" "$STAGE_DIR/bin/swu-checkin"
chmod 0755 "$STAGE_DIR/bin/swu-checkin"
ln -s swu-checkin "$STAGE_DIR/bin/swu-checkin-notify"
cp "$REPO_ROOT/LICENSE" "$STAGE_DIR/LICENSE"

for unit in "$REPO_ROOT"/deploy/systemd-rust/*.service "$REPO_ROOT"/deploy/systemd-rust/*.timer; do
  [[ -e "$unit" ]] || continue
  cp "$unit" "$STAGE_DIR/deploy/systemd/$(basename "$unit")"
  chmod 0644 "$STAGE_DIR/deploy/systemd/$(basename "$unit")"
done

if [[ "$WITH_OCR" -eq 1 ]]; then
  mkdir -p "$STAGE_DIR/lib" "$STAGE_DIR/ocr"
  MANIFEST_PATH="$REPO_ROOT/packaging/rust/ort-manifest.json"
  if [[ -z "$OCR_DIR" || ! -d "$OCR_DIR" ]]; then
    echo "--with-ocr requires an OCR asset directory via --ocr-dir or SWU_OCR_DIR" >&2
    exit 1
  fi
  if [[ -z "$(find "$OCR_DIR" -maxdepth 1 -type f -print -quit)" ]]; then
    echo "OCR asset directory is empty: ${OCR_DIR}" >&2
    exit 1
  fi
  cp -a "$OCR_DIR"/. "$STAGE_DIR/ocr/"

  if [[ -n "$ORT_LIB_PATH" ]]; then
    python3 - "$MANIFEST_PATH" "$ORT_KEY" "$ORT_LIB_PATH" "$STAGE_DIR/lib/libonnxruntime.so" <<'PY'
import hashlib, json, shutil, sys
from pathlib import Path
manifest = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
entry = manifest["libraries"][sys.argv[2]]
src = Path(sys.argv[3])
data = src.read_bytes()
if len(data) != entry["bytes"]:
    raise SystemExit(f"{sys.argv[2]} libonnxruntime.so byte size mismatch: {len(data)} != {entry['bytes']}")
actual = hashlib.sha256(data).hexdigest()
if actual != entry["sha256"]:
    raise SystemExit(f"{sys.argv[2]} libonnxruntime.so sha256 mismatch: {actual} != {entry['sha256']}")
shutil.copyfile(src, sys.argv[4])
PY
  else
    if [[ -z "$ORT_NUPKG" ]]; then
      ORT_URL="$(python3 - "$MANIFEST_PATH" <<'PY'
import json, sys
from pathlib import Path
print(json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))["source"])
PY
)"
      ORT_NUPKG="$STAGE_DIR/ort.nupkg"
      curl --fail --location --retry 3 "$ORT_URL" -o "$ORT_NUPKG"
    fi
    python3 - "$MANIFEST_PATH" "$ORT_KEY" "$ORT_NUPKG" "$STAGE_DIR" <<'PY'
import hashlib, json, sys, zipfile
from pathlib import Path
manifest = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
ort_key = sys.argv[2]
pkg_path = Path(sys.argv[3])
stage = Path(sys.argv[4])
if pkg_path.stat().st_size != manifest["bytes"]:
    raise SystemExit("ORT NuGet package size mismatch")
with pkg_path.open("rb") as fh:
    if hashlib.file_digest(fh, "sha256").hexdigest() != manifest["sha256"]:
        raise SystemExit("ORT NuGet package SHA-256 mismatch")
    with zipfile.ZipFile(fh) as zf:
        entry = manifest["libraries"][ort_key]
        raw = zf.read(entry["path"])
        if len(raw) != entry["bytes"]:
            raise SystemExit(f"{ort_key} libonnxruntime.so size mismatch")
        if hashlib.sha256(raw).hexdigest() != entry["sha256"]:
            raise SystemExit(f"{ort_key} libonnxruntime.so SHA-256 mismatch")
        (stage / "lib" / "libonnxruntime.so").write_bytes(raw)
        notice_dir = stage / "licenses" / f"onnxruntime-{manifest['version']}"
        for name in zf.namelist():
            upper = Path(name).name.upper()
            if upper.startswith(("LICENSE", "THIRDPARTYNOTICES", "NOTICE")):
                notice_dir.mkdir(parents=True, exist_ok=True)
                (notice_dir / Path(name).name).write_bytes(zf.read(name))
PY
    if [[ -f "$STAGE_DIR/ort.nupkg" ]]; then
      rm -f -- "$STAGE_DIR/ort.nupkg"
    fi
  fi
  chmod 0755 "$STAGE_DIR/lib/libonnxruntime.so"
  python3 - "$STAGE_DIR/lib/libonnxruntime.so" <<'PY'
import re, subprocess, sys
out = subprocess.check_output(["readelf", "--version-info", "-W", sys.argv[1]], text=True)
versions = [tuple(map(int, v.split("."))) for v in re.findall(r"\bGLIBC_(\d+(?:\.\d+)+)\b", out)]
if versions and max(versions) > (2, 28):
    raise SystemExit(f"libonnxruntime.so exceeds GLIBC_2.28 ceiling: {max(versions)}")
PY
fi

mkdir -p "$OUTPUT_DIR"
OUTPUT_ABS="$(cd -- "$OUTPUT_DIR" && pwd)"

python3 - "$REPO_ROOT" "$STAGE_DIR" "$OUTPUT_ABS" "$RUST_TARGET" "$ARCH" "$WITH_OCR" "$OCR_TAG" "$MAX_GLIBC" "$BUDGET_BYTES" <<'PY'
import gzip
import hashlib
import io
import json
import os
import resource
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
from pathlib import Path

(
    repo_root_s,
    stage_s,
    output_s,
    rust_target,
    arch,
    with_ocr_s,
    ocr_tag,
    max_glibc,
    budget_s,
) = sys.argv[1:]

repo_root = Path(repo_root_s)
stage = Path(stage_s)
output_dir = Path(output_s)
with_ocr = with_ocr_s == "1"
budget_bytes = int(budget_s)
feature_args = ["--no-default-features", "--features", "ocr"] if with_ocr else ["--no-default-features"]


def cmd(*args):
    return subprocess.check_output(args, cwd=repo_root, text=True, encoding="utf-8").strip()


def digest(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def encoded(value) -> bytes:
    return (json.dumps(value, ensure_ascii=False, indent=2, sort_keys=True) + "\n").encode("utf-8")


graph = cmd(
    "cargo",
    "tree",
    "--locked",
    "-p",
    "swu-cli",
    *feature_args,
    "--target",
    rust_target,
    "--edges",
    "normal",
    "--prefix",
    "none",
    "--format",
    "{p}",
)
linked = {tuple(line.split()[:2]) for line in graph.splitlines() if line.strip()}
meta = json.loads(cmd("cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", rust_target))
packages = []
for pkg in sorted(meta["packages"], key=lambda p: p["id"]):
    key = (pkg["name"], "v" + pkg["version"])
    if key not in linked:
        continue
    if pkg["source"] is None:
        rel_paths = ["LICENSE"]
    else:
        folder = Path(pkg["manifest_path"]).parent
        docs = set()
        for child in folder.iterdir():
            if child.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE")):
                docs.update(child.rglob("*") if child.is_dir() else [child])
        if pkg["license_file"]:
            docs.add(folder / pkg["license_file"])
        rel_paths = []
        for doc in sorted(p for p in docs if p.is_file()):
            rel = doc.resolve().relative_to(folder.resolve()).as_posix()
            dst_rel = f"licenses/{pkg['name']}-{pkg['version']}/{rel}"
            dst_path = stage / dst_rel
            dst_path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(doc, dst_path)
            rel_paths.append(dst_rel)
        if not rel_paths:
            raise RuntimeError("missing upstream license text for " + pkg["name"])
    packages.append(
        {
            "name": pkg["name"],
            "version": pkg["version"],
            "license": pkg["license"] or "LicenseRef-MatchAll",
            "files": {p: digest((stage / p).read_bytes()) for p in rel_paths},
        }
    )

if len(packages) != len(linked):
    raise RuntimeError("could not resolve every runtime dependency")

(stage / "LICENSE-INVENTORY.json").write_bytes(encoded(packages))

pkg_meta = next(p for p in meta["packages"] if p["name"] == "swu-cli")
version = pkg_meta["version"]
commit = cmd("git", "rev-parse", "HEAD")
rustc_version = cmd("rustc", "-V")

build_info = {
    "arch": arch,
    "commit": commit,
    "maximum_glibc": max_glibc,
    "ocr": with_ocr,
    "profile": "release",
    "rpath": "$ORIGIN/../lib",
    "rustc": rustc_version,
    "target": rust_target,
    "version": version,
}
(stage / "BUILD-INFO.json").write_bytes(encoded(build_info))

regular_files = {}
for path in sorted(stage.rglob("*")):
    if path.is_symlink() or not path.is_file():
        continue
    rel = path.relative_to(stage).as_posix()
    if rel == "SHA256SUMS.txt":
        continue
    regular_files[rel] = path.read_bytes()

sums_text = "".join(f"{digest(data)}  {rel}\n" for rel, data in sorted(regular_files.items())).encode("utf-8")
regular_files["SHA256SUMS.txt"] = sums_text
(stage / "SHA256SUMS.txt").write_bytes(sums_text)

archive_name = f"swu-checkin-{version}-linux-{arch}-{ocr_tag}.tar.gz"
archive_path = output_dir / archive_name

with archive_path.open("wb") as raw, gzip.GzipFile(
    fileobj=raw, mode="wb", filename="", mtime=0, compresslevel=9
) as gz:
    with tarfile.open(fileobj=gz, mode="w", format=tarfile.PAX_FORMAT) as tar:
        for rel, data in sorted(regular_files.items()):
            entry = tarfile.TarInfo(rel)
            entry.mode = 0o755 if (rel.startswith("bin/") or rel.startswith("lib/")) else 0o644
            entry.size = len(data)
            tar.addfile(entry, io.BytesIO(data))
        alias = tarfile.TarInfo("bin/swu-checkin-notify")
        alias.type = tarfile.SYMTYPE
        alias.mode = 0o777
        alias.linkname = "swu-checkin"
        tar.addfile(alias)

archive_bytes = archive_path.stat().st_size
archive_sha256 = digest(archive_path.read_bytes())
if archive_bytes > budget_bytes:
    raise SystemExit(f"Archive {archive_name} ({archive_bytes} bytes) exceeds budget ({budget_bytes} bytes)")

outer_sums = output_dir / "SHA256SUMS.txt"
existing = {}
if outer_sums.exists():
    for line in outer_sums.read_text(encoding="utf-8").splitlines():
        if "  " in line:
            h, name = line.split("  ", 1)
            existing[name] = h
existing[archive_name] = archive_sha256
outer_sums.write_text(
    "".join(f"{h}  {name}\n" for name, h in sorted(existing.items())),
    encoding="utf-8",
)

cold_start_ms = None
peak_rss_kb = None
first_ocr_ms = None
host_arch = os.uname().machine
if (host_arch == arch) or (host_arch == "amd64" and arch == "x86_64") or (host_arch == "arm64" and arch == "aarch64"):
    with tempfile.TemporaryDirectory() as verify_dir:
        verify_path = Path(verify_dir)
        with tarfile.open(archive_path, "r:gz") as tf:
            tf.extractall(verify_path, filter="tar")
        subprocess.run(["sha256sum", "-c", "SHA256SUMS.txt"], cwd=verify_path, check=True)
        cli_bin = verify_path / "bin" / "swu-checkin"
        env = {k: v for k, v in os.environ.items() if not k.startswith("SWU")}
        env["SWU_OCR_DIR"] = "/nonexistent/unused-ocr"
        t0 = time.perf_counter()
        subprocess.run([str(cli_bin), "--help"], env=env, check=True, stdout=subprocess.DEVNULL)
        cold_start_ms = round((time.perf_counter() - t0) * 1000, 2)
        subprocess.run(
            [str(cli_bin), "status", "--file", str(verify_path / "missing.json")],
            env=env,
            check=True,
            stdout=subprocess.DEVNULL,
        )
        usage = resource.getrusage(resource.RUSAGE_CHILDREN)
        peak_rss_kb = int(usage.ru_maxrss)

metrics = {
    "arch": arch,
    "archive": archive_name,
    "archive_bytes": archive_bytes,
    "archive_sha256": archive_sha256,
    "binary_bytes": len(regular_files["bin/swu-checkin"]),
    "budget_bytes": budget_bytes,
    "cold_start_ms": cold_start_ms,
    "commit": commit,
    "first_ocr_ms": first_ocr_ms,
    "maximum_glibc": max_glibc,
    "ocr": with_ocr,
    "peak_rss_kb": peak_rss_kb,
    "target": rust_target,
    "unpacked_regular_bytes": sum(len(v) for v in regular_files.values()),
    "version": version,
    "within_budget": archive_bytes <= budget_bytes,
}
(output_dir / "METRICS.json").write_bytes(encoded(metrics))
print(encoded(metrics).decode("utf-8"), end="")
PY
