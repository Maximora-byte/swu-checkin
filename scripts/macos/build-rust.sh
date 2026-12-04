#!/usr/bin/env bash
# Native macOS Rust .app and standalone CLI build. Ad-hoc signed, unnotarized preview.
set -euo pipefail

[[ "$(uname -s)" == Darwin ]] || { echo 'Build requires macOS.' >&2; exit 1; }
arch="$(uname -m)"
case "$arch" in
  arm64)
    target="aarch64-apple-darwin"
    ort_key="osx-arm64"
    ;;
  x86_64)
    target="x86_64-apple-darwin"
    ort_key="osx-x64"
    ;;
  *)
    echo "Unsupported macOS architecture: $arch" >&2
    exit 1
    ;;
esac

root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"

python_path="${PYTHON:-python3}"
build_dir="$root/build/macos-rust"
dist_dir="$root/dist/macos"
ort_cache="$build_dir/ort"
mkdir -p "$ort_cache"

export SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}"
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=${root}=workspace"$'\x1f'"--remap-path-prefix=${cargo_home}=cargo-home"

version="$("$python_path" -c 'import tomllib, pathlib; print(tomllib.loads(pathlib.Path("Cargo.toml").read_text("utf-8"))["workspace"]["package"]["version"])')"
if [[ ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "Invalid numeric version: $version" >&2
  exit 1
fi

rustc_ver="$(rustc -V)"
cargo build --release --locked -p swu-desktop --target "$target"
cargo build --release --locked -p swu-cli --no-default-features --target "$target"

target_dir="$("$python_path" -c 'import json, subprocess; print(json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], text=True))["target_directory"])')"
desktop_bin="$target_dir/$target/release/SWUCheckin"
cli_bin="$target_dir/$target/release/swu-checkin"
[[ -f "$desktop_bin" && -f "$cli_bin" ]] || { echo 'Release binaries missing.' >&2; exit 1; }

ort_manifest="$root/packaging/rust/ort-manifest.json"
ort_nupkg="${SWU_ORT_NUPKG:-}"
if [[ -z "$ort_nupkg" ]]; then
  ort_ver="$("$python_path" -c 'import json, pathlib, sys; print(json.loads(pathlib.Path(sys.argv[1]).read_text())["version"])' "$ort_manifest")"
  ort_url="$("$python_path" -c 'import json, pathlib, sys; print(json.loads(pathlib.Path(sys.argv[1]).read_text())["source"])' "$ort_manifest")"
  ort_nupkg="$ort_cache/Microsoft.ML.OnnxRuntime.${ort_ver}.nupkg"
  if [[ ! -f "$ort_nupkg" ]]; then
    curl --fail --location --retry 3 "$ort_url" -o "$ort_nupkg"
  fi
fi

rm -rf "$dist_dir"
mkdir -p "$dist_dir"
app="$dist_dir/SWUCheckin.app"
macos_dir="$app/Contents/MacOS"
frameworks_dir="$app/Contents/Frameworks"
resources_dir="$app/Contents/Resources"
info_dir="$resources_dir/build-info"
ort_lic_dir="$info_dir/licenses/onnxruntime"
mkdir -p "$macos_dir" "$frameworks_dir" "$resources_dir" "$ort_lic_dir"

cp "$desktop_bin" "$macos_dir/SWUCheckin"
cp "$cli_bin" "$macos_dir/swu-checkin"
chmod 755 "$macos_dir/SWUCheckin" "$macos_dir/swu-checkin"
cp "$root/LICENSE" "$resources_dir/LICENSE"
if [[ -f "$root/docs/macos-desktop.md" ]]; then
  cp "$root/docs/macos-desktop.md" "$resources_dir/macos-desktop.md"
fi

# Extract and verify target libonnxruntime.dylib and ORT notices
"$python_path" - "$ort_nupkg" "$ort_manifest" "$ort_key" "$frameworks_dir/libonnxruntime.dylib" "$ort_lic_dir" <<'PY'
import hashlib, json, pathlib, sys, zipfile
nupkg, manifest_path, ort_key, out_dylib, out_lic_dir = sys.argv[1:6]
manifest = json.loads(pathlib.Path(manifest_path).read_text(encoding='utf-8'))
pkg_data = pathlib.Path(nupkg).read_bytes()
if len(pkg_data) != manifest['bytes'] or hashlib.sha256(pkg_data).hexdigest() != manifest['sha256']:
    raise RuntimeError('ONNX Runtime nupkg size or SHA256 mismatch')
entry = manifest['libraries'][ort_key]
with zipfile.ZipFile(nupkg) as zf:
    members = [m for m in zf.infolist() if m.filename == entry['path']]
    if len(members) != 1:
        raise RuntimeError(f'Missing or ambiguous {ort_key} dylib in nupkg')
    lib_bytes = zf.read(members[0])
    if len(lib_bytes) != entry['bytes'] or hashlib.sha256(lib_bytes).hexdigest() != entry['sha256']:
        raise RuntimeError(f'{ort_key} libonnxruntime.dylib size or SHA256 mismatch')
    pathlib.Path(out_dylib).write_bytes(lib_bytes)
    lic_count = 0
    for info in zf.infolist():
        if info.filename.endswith('/'):
            continue
        low = pathlib.PurePosixPath(info.filename).name.lower()
        if any(tok in low for tok in ('license', 'thirdpartynotices', 'notice')):
            rel = info.filename.replace('/', '__')
            (pathlib.Path(out_lic_dir) / rel).write_bytes(zf.read(info))
            lic_count += 1
    if lic_count == 0:
        raise RuntimeError('ONNX Runtime license/notices missing from nupkg')
PY
chmod 755 "$frameworks_dir/libonnxruntime.dylib"

# Optional Stage 2 OCR models
SWU_REQUIRE_OCR="${SWU_REQUIRE_OCR:-0}"
SWU_OCR_LICENSE_FILE="${SWU_OCR_LICENSE_FILE:-}"
ocr_bundled="false"
ocr_src="${SWU_OCR_ASSETS_DIR:-}"
if [[ -z "$ocr_src" ]]; then
  for cand in "$root/packaging/rust/ocr" "$root/crates/swu-ocr/assets"; do
    if [[ -d "$cand" ]]; then
      ocr_src="$cand"
      break
    fi
  done
fi
if [[ -n "$ocr_src" && -d "$ocr_src" && -n "$(find "$ocr_src" -mindepth 1 -maxdepth 1)" ]]; then
  if [[ -L "$ocr_src" ]] || [[ -n "$(find "$ocr_src" -type l)" ]]; then
    echo "Symlink is forbidden in OCR assets directory: $ocr_src" >&2
    exit 1
  fi
  mkdir -p "$resources_dir/ocr"
  cp -R "$ocr_src"/. "$resources_dir/ocr/"
  if [[ -n "$(find "$resources_dir/ocr" -type l)" ]]; then
    echo "Symlink is forbidden in bundled ocr/." >&2
    exit 1
  fi
  for required_ocr in common_old.onnx charset.json ocr-manifest.json; do
    req_path="$resources_dir/ocr/$required_ocr"
    if [[ -L "$req_path" || ! -f "$req_path" || ! -s "$req_path" ]]; then
      echo "Missing, symlinked, or empty required OCR asset: $req_path" >&2
      exit 1
    fi
  done
  ocr_bundled="true"
elif [[ "$SWU_REQUIRE_OCR" == "1" || "$SWU_REQUIRE_OCR" == "true" ]]; then
  echo "OCR assets directory is required when SWU_REQUIRE_OCR=$SWU_REQUIRE_OCR." >&2
  exit 1
fi

ocr_manifest="$root/packaging/rust/ocr-manifest.json"
if [[ "$ocr_bundled" == "true" ]]; then
  if [[ -z "$SWU_OCR_LICENSE_FILE" || -L "$SWU_OCR_LICENSE_FILE" || ! -f "$SWU_OCR_LICENSE_FILE" || ! -s "$SWU_OCR_LICENSE_FILE" ]]; then
    echo "SWU_OCR_LICENSE_FILE must point to a non-empty regular LICENSE file when OCR is bundled." >&2
    exit 1
  fi
  if [[ ! -f "$ocr_manifest" ]]; then
    echo "Missing OCR manifest: $ocr_manifest" >&2
    exit 1
  fi
fi

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key>
  <string>SWUCheckin</string>
  <key>CFBundleIdentifier</key>
  <string>io.github.maximora-byte.swu-checkin.preview</string>
  <key>CFBundleName</key>
  <string>SWUCheckin</string>
  <key>CFBundleDisplayName</key>
  <string>SWU Check-in Preview</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${version}</string>
  <key>CFBundleVersion</key>
  <string>${version}</string>
  <key>LSMinimumSystemVersion</key>
  <string>15.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSHumanReadableCopyright</key>
  <string>Developed by MatchAll; see bundled LICENSE for license terms and attribution</string>
</dict>
</plist>
PLIST

# Fix dylib install name & executable references
install_name_tool -id "@executable_path/../Frameworks/libonnxruntime.dylib" "$frameworks_dir/libonnxruntime.dylib"
for bin in "$macos_dir/SWUCheckin" "$macos_dir/swu-checkin"; do
  while IFS= read -r dep; do
    if [[ "$dep" == *libonnxruntime* && "$dep" != "@executable_path/../Frameworks/libonnxruntime.dylib" ]]; then
      install_name_tool -change "$dep" "@executable_path/../Frameworks/libonnxruntime.dylib" "$bin"
    fi
  done < <(otool -L "$bin" | awk 'NR>1 {print $1}')
  if ! otool -l "$bin" | grep -q "@executable_path/../Frameworks"; then
    install_name_tool -add_rpath "@executable_path/../Frameworks" "$bin" || true
  fi
done

# Build license inventory and provenance before signing
"$python_path" - "$root" "$info_dir" "$ort_manifest" "$ort_key" "$target" "$arch" "$version" "$rustc_ver" "$ocr_bundled" "$ocr_manifest" "$SWU_OCR_LICENSE_FILE" <<'PY'
import hashlib, json, os, pathlib, platform, shutil, subprocess, sys
root, info_dir, ort_manifest_path, ort_key, target, arch, version, rustc_ver, ocr_bundled, ocr_manifest_path, ocr_license_path = sys.argv[1:12]
root = pathlib.Path(root)
info_dir = pathlib.Path(info_dir)
ort_manifest = json.loads(pathlib.Path(ort_manifest_path).read_text(encoding='utf-8'))
rust_lic_root = root / 'packaging/rust/licenses'
rust_sources = json.loads((rust_lic_root / 'SOURCES.json').read_text(encoding='utf-8'))

def cmd(*args):
    return subprocess.check_output(args, cwd=root, text=True, encoding='utf-8').strip()

def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()

linked = set()
for tree_args in (
    ['cargo', 'tree', '--locked', '-p', 'swu-desktop', '--target', target, '--edges', 'normal', '--prefix', 'none', '--format', '{p}'],
    ['cargo', 'tree', '--locked', '-p', 'swu-cli', '--no-default-features', '--target', target, '--edges', 'normal', '--prefix', 'none', '--format', '{p}'],
):
    for line in cmd(*tree_args).splitlines():
        if line.strip():
            linked.add(tuple(line.split()[:2]))

meta = json.loads(cmd('cargo', 'metadata', '--locked', '--format-version', '1', '--filter-platform', target))
components = []
missing = []
for pkg in sorted(meta['packages'], key=lambda p: p['id']):
    key = (pkg['name'], 'v' + pkg['version'])
    if key not in linked:
        continue
    if pkg['source'] is None:
        dest = info_dir / 'licenses' / pkg['name'] / 'LICENSE'
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(root / 'LICENSE', dest)
        rel = dest.relative_to(info_dir).as_posix()
        files = [{'path': rel, 'sha256': sha256_bytes(dest.read_bytes()), 'source': 'workspace root LICENSE'}]
    else:
        folder = pathlib.Path(pkg['manifest_path']).parent
        docs = set()
        for child in folder.iterdir():
            if child.name.upper().startswith(('LICENSE', 'LICENCE', 'COPYING', 'COPYRIGHT', 'NOTICE', 'UNLICENSE')):
                docs.update(child.rglob('*') if child.is_dir() else [child])
        if pkg.get('license_file'):
            docs.add(folder / pkg['license_file'])
        files = []
        for doc in sorted(p for p in docs if p.is_file()):
            rel_in_pkg = doc.resolve().relative_to(folder.resolve()).as_posix()
            dest = info_dir / 'licenses' / f"{pkg['name']}-{pkg['version']}" / rel_in_pkg
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(doc, dest)
            rel_out = dest.relative_to(info_dir).as_posix()
            files.append({
                'path': rel_out,
                'sha256': sha256_bytes(dest.read_bytes()),
                'source': f"crate {pkg['name']}=={pkg['version']}: {rel_in_pkg}",
            })
        if not files:
            crate_key = f"{pkg['name']}=={pkg['version']}"
            for fname in rust_sources['crates'].get(crate_key, ()):
                entry = rust_sources['files'][fname]
                src = rust_lic_root / fname
                data = src.read_bytes()
                if sha256_bytes(data) != entry['sha256']:
                    raise RuntimeError(f'Pinned upstream Rust license SHA256 mismatch: {fname}')
                dest = info_dir / 'licenses' / f"{pkg['name']}-{pkg['version']}" / fname
                dest.parent.mkdir(parents=True, exist_ok=True)
                dest.write_bytes(data)
                rel_out = dest.relative_to(info_dir).as_posix()
                files.append({
                    'path': rel_out,
                    'sha256': entry['sha256'],
                    'source': entry['source'],
                })
        if not files:
            missing.append(pkg['name'])
    components.append({
        'name': pkg['name'],
        'version': pkg['version'],
        'license': pkg.get('license') or 'LicenseRef-MatchAll',
        'files': files,
    })

ort_files = []
for p in sorted((info_dir / 'licenses' / 'onnxruntime').rglob('*')):
    if p.is_file():
        rel_out = p.relative_to(info_dir).as_posix()
        ort_files.append({
            'path': rel_out,
            'sha256': sha256_bytes(p.read_bytes()),
            'source': f"Microsoft.ML.OnnxRuntime=={ort_manifest['version']}: {p.name}",
        })
components.append({
    'name': 'Microsoft.ML.OnnxRuntime',
    'version': ort_manifest['version'],
    'license': 'MIT',
    'files': ort_files,
})

if ocr_bundled == 'true':
    ocr_meta = json.loads(pathlib.Path(ocr_manifest_path).read_text(encoding='utf-8'))
    lic_meta = ocr_meta['assets']['LICENSE']
    lic_src = pathlib.Path(ocr_license_path)
    if lic_src.is_symlink() or not lic_src.is_file():
        raise RuntimeError('OCR license file missing or is a symlink')
    lic_bytes = lic_src.read_bytes()
    if not lic_bytes or len(lic_bytes) != lic_meta['bytes'] or sha256_bytes(lic_bytes) != lic_meta['sha256']:
        raise RuntimeError('OCR license file size or SHA256 mismatch')
    ocr_lic_dest = info_dir / 'licenses' / f"{ocr_meta['package']}-{ocr_meta['version']}" / 'LICENSE'
    ocr_lic_dest.parent.mkdir(parents=True, exist_ok=True)
    ocr_lic_dest.write_bytes(lic_bytes)
    components.append({
        'name': ocr_meta['package'],
        'version': ocr_meta['version'],
        'license': ocr_meta['license'],
        'files': [{
            'path': ocr_lic_dest.relative_to(info_dir).as_posix(),
            'sha256': lic_meta['sha256'],
            'source': f"ddddocr=={ocr_meta['version']} ({ocr_meta['wheel']['source']}): {lic_meta['wheel_path']}",
        }],
    })

inventory = {'schema_version': 1, 'components': components, 'missing': missing}
(info_dir / 'LICENSE-INVENTORY.json').write_text(json.dumps(inventory, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
if missing:
    raise RuntimeError('Missing upstream crate license texts: ' + ', '.join(missing))

commit = cmd('git', 'rev-parse', 'HEAD')
info = {
    'application_version': version,
    'developer': 'MatchAll',
    'source_commit': commit,
    'commit': commit,
    'source_tree': cmd('git', 'rev-parse', 'HEAD^{tree}'),
    'source_dirty': bool(cmd('git', 'status', '--porcelain')),
    'cargo_lock_sha256': sha256_bytes((root / 'Cargo.lock').read_bytes()),
    'macos': platform.mac_ver()[0],
    'architecture': arch,
    'rustc': rustc_ver,
    'minimum_declared_macos': '15.0',
    'preview': True,
    'signature': 'ad-hoc; no Developer ID',
    'notarized': False,
    'keychain_ci_smoke_passed': os.getenv('SWU_KEYCHAIN_SMOKE_PASSED') == 'true',
    'onnxruntime': {
        'version': ort_manifest['version'],
        'sha256': ort_manifest['libraries'][ort_key]['sha256'],
    },
    'ocr_bundled': ocr_bundled == 'true',
    'checks': [
        'Slint GUI + busy/idle close guard',
        'TLS trust assets',
        'runtime lock',
        'scheduled mode rejected',
        'bundled original license hashes',
    ],
}
(info_dir / 'BUILD-INFO.json').write_text(json.dumps(info, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
PY

# Verify no symlinks inside Resources/build-info before signing
"$python_path" - "$app" "$arch" "$ocr_bundled" <<'PY'
import json, pathlib, subprocess, sys
app = pathlib.Path(sys.argv[1])
arch = sys.argv[2]
ocr_bundled = sys.argv[3]
exe = app / 'Contents/MacOS/SWUCheckin'
dylib = app / 'Contents/Frameworks/libonnxruntime.dylib'
for bin_path in (exe, dylib):
    archs = subprocess.check_output(['lipo', '-archs', str(bin_path)], text=True).strip()
    if archs != arch:
        raise RuntimeError(f'{bin_path.name} arch mismatch: {archs} != {arch}')
resources = app / 'Contents/Resources'
info = resources / 'build-info'
assert not (resources / 'LICENSE').is_symlink()
assert not info.is_symlink()
if ocr_bundled == 'true':
    ocr_dir = resources / 'ocr'
    assert ocr_dir.is_dir() and not ocr_dir.is_symlink()
    assert all(not p.is_symlink() for p in ocr_dir.rglob('*'))
    for req in ('common_old.onnx', 'charset.json', 'ocr-manifest.json'):
        req_path = ocr_dir / req
        assert req_path.is_file() and not req_path.is_symlink() and req_path.stat().st_size > 0
inv = json.loads((info / 'LICENSE-INVENTORY.json').read_text(encoding='utf-8'))
assert inv['schema_version'] == 1 and not inv['missing']
for comp in inv['components']:
    assert comp['files']
    for item in comp['files']:
        p = info / item['path']
        assert p.is_file()
        assert all(not anc.is_symlink() for anc in (p, *p.parents) if anc.is_relative_to(info))
PY

# Ad-hoc signature and strict verification
codesign --force --sign - "$frameworks_dir/libonnxruntime.dylib"
codesign --force --deep --sign - "$app"
codesign --verify --deep --strict "$app"
sig_info="$(codesign --display --verbose=4 "$app" 2>&1)"
grep -q 'Signature=adhoc' <<<"$sig_info" || { echo 'Expected ad-hoc codesign.' >&2; exit 1; }

# Offline self-test & scheduled rejection checks
"$macos_dir/SWUCheckin" --self-test
set +e
"$macos_dir/SWUCheckin" --scheduled
scheduled_rc=$?
set -e
[[ "$scheduled_rc" -eq 1 ]] || { echo "Expected --scheduled exit 1 on macOS, got $scheduled_rc" >&2; exit 1; }
"$macos_dir/swu-checkin" --help >/dev/null

cp "$info_dir/BUILD-INFO.json" "$dist_dir/BUILD-INFO.json"
cp "$info_dir/LICENSE-INVENTORY.json" "$dist_dir/LICENSE-INVENTORY.json"

app_archive="SWUCheckin-${version}-macos15-${arch}-preview.zip"
ditto -c -k --sequesterRsrc --keepParent "$app" "$dist_dir/$app_archive"
app_bytes="$(stat -f %z "$dist_dir/$app_archive")"
max_app_bytes=$((35 * 1024 * 1024))
if (( app_bytes > max_app_bytes )); then
  echo "macOS app archive ($app_bytes bytes) exceeds 35 MiB ($max_app_bytes bytes)." >&2
  exit 1
fi

# Standalone CLI archive <= 6 MiB
cli_stage="$build_dir/cli-stage"
rm -rf "$cli_stage"
mkdir -p "$cli_stage/bin"
cp "$cli_bin" "$cli_stage/bin/swu-checkin"
cp "$root/LICENSE" "$cli_stage/LICENSE"
cp "$info_dir/BUILD-INFO.json" "$cli_stage/BUILD-INFO.json"
cp "$info_dir/LICENSE-INVENTORY.json" "$cli_stage/LICENSE-INVENTORY.json"
cp -R "$info_dir/licenses" "$cli_stage/licenses"
(cd "$cli_stage" && find . -type f ! -name 'SHA256SUMS.txt' | sed 's|^\./||' | sort | xargs shasum -a 256 > SHA256SUMS.txt)
cli_archive="swu-checkin-${version}-macos15-${arch}.tar.gz"
tar -C "$cli_stage" -czf "$dist_dir/$cli_archive" .
cli_bytes="$(stat -f %z "$dist_dir/$cli_archive")"
max_cli_bytes=$((6 * 1024 * 1024))
if (( cli_bytes > max_cli_bytes )); then
  echo "Standalone macOS CLI archive ($cli_bytes bytes) exceeds 6 MiB ($max_cli_bytes bytes)." >&2
  exit 1
fi

(cd "$dist_dir" && shasum -a 256 "$app_archive" "$cli_archive" BUILD-INFO.json LICENSE-INVENTORY.json > SHA256SUMS.txt)
echo "Built native $arch Rust macOS .app ($app_bytes bytes) and standalone CLI ($cli_bytes bytes)."
