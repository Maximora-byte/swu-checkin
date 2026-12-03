#!/usr/bin/env bash
# Build dual-ABI Android JNI libraries and UniFFI Kotlin bindings from swu-android-ffi.
set -euo pipefail

profile="debug"
offline_flag=()

while [[ $# -gt 0 ]]; do
  case "$1" in
    -Profile|--profile)
      profile="${2:?profile requires debug or release}"
      shift 2
      ;;
    --offline)
      offline_flag=(--offline)
      shift
      ;;
    *)
      echo "Usage: $0 [--profile debug|release] [--offline]" >&2
      exit 2
      ;;
  esac
done

case "$profile" in
  debug|release) ;;
  *)
    echo "Unsupported profile: $profile (expected debug or release)" >&2
    exit 2
    ;;
esac

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo_root"

resolve_ndk() {
  if [[ -n "${ANDROID_NDK_HOME:-}" && -f "${ANDROID_NDK_HOME}/source.properties" ]]; then
    printf '%s\n' "$ANDROID_NDK_HOME"
    return
  fi
  for sdk_dir in "${ANDROID_HOME:-}" "${ANDROID_SDK_ROOT:-}" "$repo_root/.local-tools/android-sdk" "$(dirname "$repo_root")/swu-checkin/.local-tools/android-sdk"; do
    [[ -n "$sdk_dir" && -d "$sdk_dir/ndk" ]] || continue
    if [[ -f "$sdk_dir/ndk/28.2.13676358/source.properties" ]]; then
      printf '%s\n' "$sdk_dir/ndk/28.2.13676358"
      return
    fi
    for candidate in "$sdk_dir"/ndk/*; do
      if [[ -f "$candidate/source.properties" ]]; then
        printf '%s\n' "$candidate"
        return
      fi
    done
  done
  echo "Android NDK not found. Set ANDROID_NDK_HOME or install NDK under ANDROID_HOME/ndk." >&2
  exit 1
}

ndk_home="$(resolve_ndk)"
readelf_bin="$(find "$ndk_home/toolchains/llvm/prebuilt" -type f -name 'llvm-readelf' | head -n 1 || true)"
if [[ -z "$readelf_bin" ]]; then
  readelf_bin="$(command -v llvm-readelf || command -v readelf)"
fi

generated_root="$repo_root/android/app/build/generated/uniffi"
jni_dir="$generated_root/jniLibs"
kotlin_dir="$generated_root/kotlin"
rm -rf "$jni_dir" "$kotlin_dir"
mkdir -p "$jni_dir" "$kotlin_dir"

feature_flags=()
if [[ "$profile" == "debug" ]]; then
  feature_flags=(--features synthetic-test)
fi

export ANDROID_NDK_HOME="$ndk_home"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"
export CARGO_TARGET_X86_64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"
unset RUSTFLAGS || true

cargo +1.89.0 ndk --platform 24 -t arm64-v8a -t x86_64 -o "$jni_dir" \
  build --release --locked "${offline_flag[@]}" --package swu-android-ffi "${feature_flags[@]}"

cargo +1.89.0 build --locked "${offline_flag[@]}" --package swu-android-ffi "${feature_flags[@]}"

target_dir="$(python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])' < <(cargo +1.89.0 metadata --no-deps --format-version 1 --locked "${offline_flag[@]}"))"
case "$(uname -s)" in
  Darwin) host_lib="$target_dir/debug/libswu_android_ffi.dylib" ;;
  Linux) host_lib="$target_dir/debug/libswu_android_ffi.so" ;;
  *) host_lib="$target_dir/debug/swu_android_ffi.dll" ;;
esac
[[ -f "$host_lib" ]] || { echo "Host cdylib missing at $host_lib" >&2; exit 1; }

cargo +1.89.0 run --locked "${offline_flag[@]}" --manifest-path "$repo_root/android/bindgen/Cargo.toml" -- \
  generate --library "$host_lib" --language kotlin \
  --config "$repo_root/crates/swu-android-ffi/uniffi.toml" \
  --out-dir "$kotlin_dir" --no-format

kotlin_out="$kotlin_dir/io/github/maximorabyte/swucheckin/bindings/swu_android_ffi.kt"
[[ -f "$kotlin_out" ]] || { echo "Expected Kotlin bindings missing: $kotlin_out" >&2; exit 1; }

if [[ "$profile" == "release" ]]; then
  if grep -Eq 'newSynthetic|debugLockTryOnce|debugLockHold|debugLockRelease' "$kotlin_out"; then
    echo "Release Kotlin bindings unexpectedly contain synthetic-test hooks!" >&2
    exit 1
  fi
else
  for sym in newSynthetic debugLockTryOnce debugLockHold debugLockRelease; do
    grep -q "$sym" "$kotlin_out" || { echo "Debug Kotlin bindings missing: $sym" >&2; exit 1; }
  done
fi

for abi in arm64-v8a x86_64; do
  so_path="$jni_dir/$abi/libswu_android_ffi.so"
  [[ -f "$so_path" ]] || { echo "Missing compiled JNI library: $so_path" >&2; exit 1; }
  echo "[$abi] $so_path ($(wc -c < "$so_path") bytes)"
  "$readelf_bin" -lW "$so_path"
  python3 - "$so_path" "$("$readelf_bin" -lW "$so_path")" <<'PY'
import sys
path, segments = sys.argv[1], sys.argv[2]
loads = 0
for line in segments.splitlines():
    if line.lstrip().startswith("LOAD "):
        loads += 1
        tokens = line.split()
        offset, vaddr, align = int(tokens[1], 16), int(tokens[2], 16), int(tokens[-1], 16)
        if align < 0x4000 or offset % 16384 != vaddr % 16384:
            raise SystemExit(f"Invalid 16 KiB ELF LOAD alignment in {path}: {line}")
if not loads:
    raise SystemExit(f"No PT_LOAD segments in {path}")
PY
  if "$readelf_bin" -d "$so_path" | grep -Eqi 'onnxruntime|libpython|chaquopy'; then
    echo "Forbidden dynamic dependency found in $so_path" >&2
    exit 1
  fi
  if [[ "$profile" == "release" ]]; then
    if "$readelf_bin" --dyn-syms -W "$so_path" | grep -Eq 'debug_lock_|new_synthetic|synthetic_'; then
      echo "Release ELF $so_path exposes synthetic-test symbols!" >&2
      exit 1
    fi
  fi
done

echo "Successfully built and verified swu_android_ffi ($profile)."
