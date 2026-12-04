[CmdletBinding()]
param(
    [string]$Python = 'python',
    [string]$Iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    [string]$OrtPackage = '',
    [string]$OcrDir = '',
    [string]$OcrLicenseFile = '',
    [switch]$RequireOcr,
    [switch]$SkipInstaller
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') { throw 'Build on Windows x64.' }

$Root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$Build = Join-Path $Root 'build\windows-rust'
$Dist = Join-Path $Root 'dist\windows'
$Bundle = Join-Path $Dist 'SWUCheckin'
$BuildInfoDir = Join-Path $Bundle 'build-info'
$OrtCache = Join-Path $Build 'ort'
$TargetTriple = 'x86_64-pc-windows-msvc'
$MaxPortableBytes = 35 * 1024 * 1024

$SavedEnv = @{}
foreach ($Name in @('SOURCE_DATE_EPOCH', 'CARGO_ENCODED_RUSTFLAGS')) {
    $SavedEnv[$Name] = [Environment]::GetEnvironmentVariable($Name, 'Process')
}

function Assert-Exit([string]$Step) {
    if ($LASTEXITCODE -ne 0) { throw "$Step failed (exit $LASTEXITCODE)." }
}

function Get-Sha256Lower([string]$Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Write-Sha256Manifest([string]$Directory, [string]$OutputFile) {
    $ResolvedOut = [IO.Path]::GetFullPath($OutputFile)
    $Lines = [Collections.Generic.List[string]]::new()
    $Files = @(Get-ChildItem -LiteralPath $Directory -Recurse -Force -File | Sort-Object FullName)
    foreach ($File in $Files) {
        if ([IO.Path]::GetFullPath($File.FullName) -eq $ResolvedOut) { continue }
        $Rel = [IO.Path]::GetRelativePath($Directory, $File.FullName).Replace('\', '/')
        $Lines.Add("$(Get-Sha256Lower $File.FullName)  $Rel")
    }
    $Text = ($Lines -join "`n") + "`n"
    [IO.File]::WriteAllText($OutputFile, $Text, [Text.UTF8Encoding]::new($false))
}

Push-Location $Root
try {
    $PythonPath = (& $Python -c 'import sys; print(sys.executable)')
    Assert-Exit 'Python resolution'
    $RustcVersion = (& rustc -V)
    Assert-Exit 'rustc check'
    $CargoVersion = (& cargo -V)
    Assert-Exit 'cargo check'
    if (-not $SkipInstaller -and -not (Test-Path -LiteralPath $Iscc -PathType Leaf)) {
        throw "Install Inno Setup 6.7.3, pass -Iscc, or pass -SkipInstaller."
    }

    $Epoch = (& git log -1 --format=%ct)
    Assert-Exit 'Source timestamp lookup'
    $env:SOURCE_DATE_EPOCH = $Epoch

    $Version = (& $PythonPath -c 'import tomllib, pathlib; print(tomllib.loads(pathlib.Path("Cargo.toml").read_text("utf-8"))["workspace"]["package"]["version"])')
    Assert-Exit 'Workspace version lookup'
    if ($Version -notmatch '^\d+\.\d+\.\d+$') {
        throw 'Installer requires a numeric major.minor.patch version.'
    }

    $OrtManifestPath = Join-Path $Root 'packaging\rust\ort-manifest.json'
    $OrtManifest = Get-Content -LiteralPath $OrtManifestPath -Raw | ConvertFrom-Json
    $WinOrt = $OrtManifest.libraries.'win-x64'

    New-Item -ItemType Directory -Force -Path $Build, $OrtCache | Out-Null
    if ([string]::IsNullOrWhiteSpace($OrtPackage)) {
        $OrtPackage = Join-Path $OrtCache "Microsoft.ML.OnnxRuntime.$($OrtManifest.version).nupkg"
        if (-not (Test-Path -LiteralPath $OrtPackage -PathType Leaf)) {
            Write-Host "Downloading pinned ONNX Runtime $($OrtManifest.version)..."
            Invoke-WebRequest -Uri $OrtManifest.source -OutFile $OrtPackage
        }
    }
    $OrtPackage = (Resolve-Path -LiteralPath $OrtPackage).Path
    if ((Get-Item -LiteralPath $OrtPackage).Length -ne [int64]$OrtManifest.bytes) {
        throw 'ONNX Runtime NuGet package byte size mismatch.'
    }
    if ((Get-Sha256Lower $OrtPackage) -ne $OrtManifest.sha256) {
        throw 'ONNX Runtime NuGet package SHA256 mismatch.'
    }

    $CargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
    $RustFlags = @(
        "--remap-path-prefix=$Root=workspace",
        "--remap-path-prefix=$CargoHome=cargo-home",
        '-Clink-arg=/Brepro'
    )
    $env:CARGO_ENCODED_RUSTFLAGS = ($RustFlags -join [char]0x1f)

    & cargo build --release --locked -p swu-desktop --target $TargetTriple
    Assert-Exit 'Rust desktop build'
    & cargo build --release --locked -p swu-cli --no-default-features --target $TargetTriple
    Assert-Exit 'Rust CLI build'

    $TargetDir = (& $PythonPath -c 'import json, subprocess; print(json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], text=True))["target_directory"])')
    Assert-Exit 'Cargo target_directory lookup'
    $DesktopExe = Join-Path $TargetDir "$TargetTriple\release\SWUCheckin.exe"
    $CliExe = Join-Path $TargetDir "$TargetTriple\release\swu-checkin.exe"
    if (-not (Test-Path -LiteralPath $DesktopExe -PathType Leaf)) { throw 'SWUCheckin.exe missing.' }
    if (-not (Test-Path -LiteralPath $CliExe -PathType Leaf)) { throw 'swu-checkin.exe missing.' }

    if (Test-Path -LiteralPath $Dist) { Remove-Item -LiteralPath $Dist -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $Bundle, $BuildInfoDir | Out-Null

    Copy-Item -LiteralPath $DesktopExe -Destination (Join-Path $Bundle 'SWUCheckin.exe')
    Copy-Item -LiteralPath $CliExe -Destination (Join-Path $Bundle 'swu-checkin.exe')
    Copy-Item -LiteralPath (Join-Path $Root 'LICENSE') -Destination (Join-Path $Bundle 'LICENSE')

    # Extract single onnxruntime.dll and ORT notices, verifying exact ort-manifest.json digest.
    $OrtLicenseDir = Join-Path $BuildInfoDir 'licenses\onnxruntime'
    New-Item -ItemType Directory -Force -Path $OrtLicenseDir | Out-Null
    $ExtractOrtPy = @'
import hashlib, json, pathlib, sys, zipfile
nupkg, manifest_path, out_dll, out_lic_dir = map(pathlib.Path, sys.argv[1:5])
manifest = json.loads(manifest_path.read_text(encoding='utf-8'))
entry = manifest['libraries']['win-x64']
with zipfile.ZipFile(nupkg) as zf:
    members = [m for m in zf.infolist() if m.filename == entry['path']]
    if len(members) != 1:
        raise RuntimeError('Missing or duplicate win-x64 onnxruntime.dll in nupkg')
    data = zf.read(members[0])
    if len(data) != entry['bytes'] or hashlib.sha256(data).hexdigest() != entry['sha256']:
        raise RuntimeError('win-x64 onnxruntime.dll size or SHA256 mismatch')
    out_dll.write_bytes(data)
    lic_count = 0
    for info in zf.infolist():
        name = info.filename
        if name.endswith('/'):
            continue
        low = pathlib.PurePosixPath(name).name.lower()
        if any(tok in low for tok in ('license', 'thirdpartynotices', 'notice')):
            rel = name.replace('/', '__')
            (out_lic_dir / rel).write_bytes(zf.read(info))
            lic_count += 1
    if lic_count == 0:
        raise RuntimeError('ONNX Runtime license/notices missing from nupkg')
'@
    & $PythonPath -c $ExtractOrtPy $OrtPackage $OrtManifestPath (Join-Path $Bundle 'onnxruntime.dll') $OrtLicenseDir
    Assert-Exit 'ONNX Runtime extraction and verification'

    $OrtDlls = @(Get-ChildItem -LiteralPath $Bundle -Recurse -Force -Filter 'onnxruntime.dll')
    if ($OrtDlls.Count -ne 1) {
        throw "Expected exactly one onnxruntime.dll in bundle, found $($OrtDlls.Count)."
    }

    # Optional Stage 2 OCR model directory verification
    $ResolvedOcrDir = $OcrDir
    if ([string]::IsNullOrWhiteSpace($ResolvedOcrDir) -and -not [string]::IsNullOrWhiteSpace($env:SWU_OCR_ASSETS_DIR)) {
        $ResolvedOcrDir = $env:SWU_OCR_ASSETS_DIR
    }
    if ([string]::IsNullOrWhiteSpace($ResolvedOcrDir)) {
        foreach ($Candidate in @((Join-Path $Root 'packaging\rust\ocr'), (Join-Path $Root 'crates\swu-ocr\assets'))) {
            if (Test-Path -LiteralPath $Candidate -PathType Container) {
                $ResolvedOcrDir = $Candidate
                break
            }
        }
    }
    $OcrBundled = $false
    $OcrManifestPath = Join-Path $Root 'packaging\rust\ocr-manifest.json'
    $ResolvedOcrLicense = ''
    if (-not [string]::IsNullOrWhiteSpace($ResolvedOcrDir)) {
        if (-not (Test-Path -LiteralPath $ResolvedOcrDir -PathType Container)) {
            throw "OCR assets directory not found: $ResolvedOcrDir"
        }
        $SrcOcrItem = Get-Item -LiteralPath $ResolvedOcrDir -Force
        if (($SrcOcrItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
            throw 'Symlink/reparse point is forbidden for OCR source directory.'
        }
        foreach ($SrcEntry in @(Get-ChildItem -LiteralPath $ResolvedOcrDir -Recurse -Force)) {
            if (($SrcEntry.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
                throw "Symlink/reparse point is forbidden in OCR source directory: $($SrcEntry.Name)"
            }
        }
        $TargetOcr = Join-Path $Bundle 'ocr'
        if (Test-Path -LiteralPath $TargetOcr) {
            Remove-Item -LiteralPath $TargetOcr -Recurse -Force
        }
        Copy-Item -LiteralPath $ResolvedOcrDir -Destination $TargetOcr -Recurse -Force
        $OcrEntries = @(Get-ChildItem -LiteralPath $TargetOcr -Recurse -Force)
        $OcrFiles = @($OcrEntries | Where-Object { -not $_.PSIsContainer })
        if ($OcrFiles.Count -eq 0) { throw 'OCR directory is empty.' }
        foreach ($Entry in $OcrEntries) {
            if (($Entry.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
                throw 'Symlink/reparse point is forbidden in ocr/.'
            }
        }
        foreach ($F in $OcrFiles) {
            if ($F.Length -eq 0) { throw "Empty OCR asset: $($F.Name)" }
        }
        foreach ($RequiredOcrFile in @('common_old.onnx', 'charset.json', 'ocr-manifest.json')) {
            $RequiredOcrPath = Join-Path $TargetOcr $RequiredOcrFile
            if (-not (Test-Path -LiteralPath $RequiredOcrPath -PathType Leaf)) {
                throw "Missing required OCR asset in ocr/: $RequiredOcrFile"
            }
            $RequiredOcrItem = Get-Item -LiteralPath $RequiredOcrPath -Force
            if (($RequiredOcrItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
                throw "Symlink/reparse point is forbidden in ocr/: $RequiredOcrFile"
            }
            if ($RequiredOcrItem.Length -eq 0) {
                throw "Empty required OCR asset in ocr/: $RequiredOcrFile"
            }
        }

        if (-not (Test-Path -LiteralPath $OcrManifestPath -PathType Leaf)) {
            throw "Missing OCR manifest: $OcrManifestPath"
        }
        $ResolvedOcrLicense = $OcrLicenseFile
        if ([string]::IsNullOrWhiteSpace($ResolvedOcrLicense) -and -not [string]::IsNullOrWhiteSpace($env:SWU_OCR_LICENSE_FILE)) {
            $ResolvedOcrLicense = $env:SWU_OCR_LICENSE_FILE
        }
        if ([string]::IsNullOrWhiteSpace($ResolvedOcrLicense) -or -not (Test-Path -LiteralPath $ResolvedOcrLicense -PathType Leaf)) {
            throw 'OCR license file is required when OCR assets are bundled (pass -OcrLicenseFile or set SWU_OCR_LICENSE_FILE).'
        }
        $OcrLicItem = Get-Item -LiteralPath $ResolvedOcrLicense -Force
        if (($OcrLicItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
            throw 'Symlink/reparse point is forbidden for OCR license file.'
        }
        if ($OcrLicItem.Length -eq 0) {
            throw 'OCR license file is empty.'
        }
        $OcrManifest = Get-Content -LiteralPath $OcrManifestPath -Raw -Encoding UTF8 | ConvertFrom-Json
        $ExpectedOcrLicSha = [string]$OcrManifest.assets.LICENSE.sha256
        if ([string]::IsNullOrWhiteSpace($ExpectedOcrLicSha) -or (Get-Sha256Lower $ResolvedOcrLicense) -ne $ExpectedOcrLicSha.ToLowerInvariant()) {
            throw 'OCR license file SHA256 mismatch against packaging/rust/ocr-manifest.json.'
        }
        $OcrLicDestDir = Join-Path $BuildInfoDir "licenses\$($OcrManifest.package)-$($OcrManifest.version)"
        New-Item -ItemType Directory -Force -Path $OcrLicDestDir | Out-Null
        Copy-Item -LiteralPath $ResolvedOcrLicense -Destination (Join-Path $OcrLicDestDir 'LICENSE') -Force
        $OcrBundled = $true
    }
    elseif ($RequireOcr) {
        throw 'OCR assets directory is required when -RequireOcr is specified.'
    }

    # Collect Rust crate license inventory + provenance
    $MetaPy = @'
import hashlib, json, pathlib, platform, shutil, subprocess, sys
root, build_info, ort_manifest_path, target, version, rustc_ver, ocr_bundled_str, ocr_manifest_path, ocr_license_path = sys.argv[1:10]
root = pathlib.Path(root)
build_info = pathlib.Path(build_info)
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
        lic_dest = build_info / 'licenses' / pkg['name'] / 'LICENSE'
        lic_dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(root / 'LICENSE', lic_dest)
        rel = lic_dest.relative_to(build_info).as_posix()
        files = [{'path': rel, 'sha256': sha256_bytes(lic_dest.read_bytes()), 'source': 'workspace root LICENSE'}]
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
            dest = build_info / 'licenses' / f"{pkg['name']}-{pkg['version']}" / rel_in_pkg
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(doc, dest)
            rel_out = dest.relative_to(build_info).as_posix()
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
                dest = build_info / 'licenses' / f"{pkg['name']}-{pkg['version']}" / fname
                dest.parent.mkdir(parents=True, exist_ok=True)
                dest.write_bytes(data)
                rel_out = dest.relative_to(build_info).as_posix()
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

ort_lic_dir = build_info / 'licenses' / 'onnxruntime'
ort_files = []
for p in sorted(ort_lic_dir.rglob('*')):
    if p.is_file():
        rel_out = p.relative_to(build_info).as_posix()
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

if ocr_bundled_str == 'true':
    ocr_meta = json.loads(pathlib.Path(ocr_manifest_path).read_text(encoding='utf-8'))
    lic_meta = ocr_meta['assets']['LICENSE']
    lic_src = pathlib.Path(ocr_license_path)
    if lic_src.is_symlink() or not lic_src.is_file():
        raise RuntimeError('OCR license file missing or is a symlink')
    lic_bytes = lic_src.read_bytes()
    if not lic_bytes or len(lic_bytes) != lic_meta['bytes'] or sha256_bytes(lic_bytes) != lic_meta['sha256']:
        raise RuntimeError('OCR license file size or SHA256 mismatch')
    ocr_lic_dest = build_info / 'licenses' / f"{ocr_meta['package']}-{ocr_meta['version']}" / 'LICENSE'
    ocr_lic_dest.parent.mkdir(parents=True, exist_ok=True)
    ocr_lic_dest.write_bytes(lic_bytes)
    components.append({
        'name': ocr_meta['package'],
        'version': ocr_meta['version'],
        'license': ocr_meta['license'],
        'files': [{
            'path': ocr_lic_dest.relative_to(build_info).as_posix(),
            'sha256': lic_meta['sha256'],
            'source': f"ddddocr=={ocr_meta['version']} ({ocr_meta['wheel']['source']}): {lic_meta['wheel_path']}",
        }],
    })

inventory = {
    'schema_version': 1,
    'components': components,
    'missing': missing,
}
(build_info / 'LICENSE-INVENTORY.json').write_text(json.dumps(inventory, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
if missing:
    raise RuntimeError('Missing upstream crate license texts: ' + ', '.join(missing))

info = {
    'application_version': version,
    'developer': 'MatchAll',
    'source_commit': cmd('git', 'rev-parse', 'HEAD'),
    'source_tree': cmd('git', 'rev-parse', 'HEAD^{tree}'),
    'source_dirty': bool(cmd('git', 'status', '--porcelain')),
    'cargo_lock_sha256': sha256_bytes((root / 'Cargo.lock').read_bytes()),
    'rustc': rustc_ver,
    'architecture': platform.machine() or 'AMD64',
    'signature': 'unsigned',
    'preview': True,
    'onnxruntime': {
        'version': ort_manifest['version'],
        'sha256': ort_manifest['libraries']['win-x64']['sha256'],
    },
    'ocr_bundled': ocr_bundled_str == 'true',
}
(build_info / 'BUILD-INFO.json').write_text(json.dumps(info, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
'@
    $MetaOcrManifest = if ($OcrBundled) { $OcrManifestPath } else { 'unused' }
    $MetaOcrLicense = if ($OcrBundled) { $ResolvedOcrLicense } else { 'unused' }
    & $PythonPath -c $MetaPy $Root $BuildInfoDir $OrtManifestPath $TargetTriple $Version $RustcVersion ($OcrBundled.ToString().ToLowerInvariant()) $MetaOcrManifest $MetaOcrLicense
    Assert-Exit 'License inventory and build metadata generation'

    [IO.File]::WriteAllText((Join-Path $BuildInfoDir 'TOOLCHAIN.txt'), "${CargoVersion}`n${RustcVersion}`nSOURCE_DATE_EPOCH=${Epoch}`n", [Text.UTF8Encoding]::new($false))

    $BundledDesktop = Join-Path $Bundle 'SWUCheckin.exe'
    $BundledCli = Join-Path $Bundle 'swu-checkin.exe'
    $VersionInfo = [Diagnostics.FileVersionInfo]::GetVersionInfo($BundledDesktop)
    if ($VersionInfo.CompanyName -ne 'MatchAll' -or $VersionInfo.ProductVersion -ne $Version) {
        throw "SWUCheckin.exe metadata mismatch (Company='$($VersionInfo.CompanyName)', ProductVersion='$($VersionInfo.ProductVersion)')."
    }

    # Isolated offline self-test with empty temporary LOCALAPPDATA and stripped SWUDK_* env vars
    $Sandbox = Join-Path $Build 'self-test-sandbox'
    if (Test-Path -LiteralPath $Sandbox) { Remove-Item -LiteralPath $Sandbox -Recurse -Force }
    $IsolatedLocal = Join-Path $Sandbox 'LocalAppData'
    New-Item -ItemType Directory -Force -Path $IsolatedLocal | Out-Null

    $SelfTestStart = [Diagnostics.ProcessStartInfo]::new()
    $SelfTestStart.FileName = $BundledDesktop
    $SelfTestStart.ArgumentList.Add('--self-test')
    $SelfTestStart.WorkingDirectory = $Sandbox
    $SelfTestStart.UseShellExecute = $false
    $SelfTestStart.Environment['LOCALAPPDATA'] = $IsolatedLocal
    $SelfTestStart.Environment['PATH'] = "$env:SystemRoot\System32;$env:SystemRoot"
    foreach ($Key in @($SelfTestStart.Environment.Keys)) {
        if ($Key -like 'SWUDK_*') { $SelfTestStart.Environment.Remove($Key) | Out-Null }
    }
    $SelfTestProc = [Diagnostics.Process]::Start($SelfTestStart)
    if (-not $SelfTestProc.WaitForExit(180000)) {
        $SelfTestProc.Kill()
        throw 'SWUCheckin.exe --self-test timed out.'
    }
    $SelfTestProc.Refresh()
    if ($SelfTestProc.ExitCode -ne 0) {
        throw "SWUCheckin.exe --self-test failed with exit code $($SelfTestProc.ExitCode)."
    }
    if (@(Get-ChildItem -LiteralPath $IsolatedLocal -Recurse -Force -File).Count -ne 0) {
        throw 'SWUCheckin.exe --self-test unexpectedly persisted files in LOCALAPPDATA.'
    }

    $CliHelpStart = [Diagnostics.ProcessStartInfo]::new()
    $CliHelpStart.FileName = $BundledCli
    $CliHelpStart.ArgumentList.Add('--help')
    $CliHelpStart.WorkingDirectory = $Sandbox
    $CliHelpStart.UseShellExecute = $false
    $CliHelpStart.Environment['PATH'] = "$env:SystemRoot\System32;$env:SystemRoot"
    $CliHelpProc = [Diagnostics.Process]::Start($CliHelpStart)
    if (-not $CliHelpProc.WaitForExit(30000)) { $CliHelpProc.Kill(); throw 'swu-checkin.exe --help timed out.' }
    $CliHelpProc.Refresh()
    if ($CliHelpProc.ExitCode -ne 0) { throw 'swu-checkin.exe --help failed.' }

    Write-Sha256Manifest $Bundle (Join-Path $Bundle 'SHA256SUMS.txt')
    Copy-Item -LiteralPath (Join-Path $BuildInfoDir 'BUILD-INFO.json') -Destination (Join-Path $Dist 'BUILD-INFO.json')
    Copy-Item -LiteralPath (Join-Path $BuildInfoDir 'LICENSE-INVENTORY.json') -Destination (Join-Path $Dist 'LICENSE-INVENTORY.json')
    Copy-Item -LiteralPath (Join-Path $BuildInfoDir 'TOOLCHAIN.txt') -Destination (Join-Path $Dist 'TOOLCHAIN.txt')

    if (-not $SkipInstaller) {
        $InnoOutput = & $Iscc "/DAppVersion=$Version" "/DSourceRoot=$Root" "/DBundleRoot=$Bundle" "/DOutputRoot=$Dist" (Join-Path $Root 'packaging\windows\swu-checkin-rust.iss') 2>&1
        $InnoCode = $LASTEXITCODE
        $InnoOutput | ForEach-Object { Write-Host $_ }
        if ($InnoCode -ne 0) { throw "Inno Setup compilation failed (exit $InnoCode)." }
        if (($InnoOutput | Out-String) -notmatch 'Compiler engine version:.*\b6\.7\.3\b') {
            throw 'The compiled installer did not use Inno Setup 6.7.3.'
        }
        $Installer = Join-Path $Dist "SWUCheckin-$Version-win-x64-Setup.exe"
        if (-not (Test-Path -LiteralPath $Installer -PathType Leaf)) { throw 'Installer was not produced.' }
    }

    # Build deterministic Portable ZIP <= 35 MiB
    $Portable = Join-Path $Dist "SWUCheckin-$Version-win-x64-Portable.zip"
    $PackPortablePy = @'
import hashlib, os, pathlib, re, sys, time, zipfile
app, output, readme = map(pathlib.Path, sys.argv[1:4])
reserved = {'SHA256SUMS.txt', 'README-PORTABLE.txt', 'BUILD-INFO.json', 'LICENSE-INVENTORY.json', 'TOOLCHAIN.txt'}
files = {}
for path in sorted(app.rglob('*')):
    if path.is_symlink():
        raise RuntimeError('Portable archive cannot contain symlinks')
    if not path.is_file():
        continue
    name = path.relative_to(app).as_posix()
    if name in reserved:
        continue
    if any(re.search(r'[<>:"\\|?*\x00-\x1f]', p) or p.endswith(('.', ' ')) for p in path.relative_to(app).parts):
        raise RuntimeError(f'Unsafe filename in portable archive: {name}')
    files[name] = path
files.update({
    'README-PORTABLE.txt': readme,
    'BUILD-INFO.json': app / 'build-info/BUILD-INFO.json',
    'LICENSE-INVENTORY.json': app / 'build-info/LICENSE-INVENTORY.json',
    'TOOLCHAIN.txt': app / 'build-info/TOOLCHAIN.txt',
})
epoch = max(int(os.environ.get('SOURCE_DATE_EPOCH', '315532800')), 315532800)
ts = time.gmtime(epoch)[:6]
lines = []
tmp = output.with_suffix('.zip.tmp')
try:
    with zipfile.ZipFile(tmp, 'w', compression=zipfile.ZIP_DEFLATED, compresslevel=6) as zf:
        for name, src in sorted(files.items()):
            data = src.read_bytes()
            lines.append(f'{hashlib.sha256(data).hexdigest()}  {name}')
            info = zipfile.ZipInfo(f'SWUCheckin/{name}', date_time=ts)
            info.compress_type = zipfile.ZIP_DEFLATED
            info.create_system = 0
            info.external_attr = 0x20
            zf.writestr(info, data)
        manifest = ('\n'.join(lines) + '\n').encode('utf-8')
        info = zipfile.ZipInfo('SWUCheckin/SHA256SUMS.txt', date_time=ts)
        info.compress_type = zipfile.ZIP_DEFLATED
        info.create_system = 0
        info.external_attr = 0x20
        zf.writestr(info, manifest)
    tmp.replace(output)
finally:
    tmp.unlink(missing_ok=True)
'@
    & $PythonPath -c $PackPortablePy $Bundle $Portable (Join-Path $Root 'packaging\windows\README-PORTABLE.txt')
    Assert-Exit 'Portable ZIP packaging'

    $PortableBytes = (Get-Item -LiteralPath $Portable).Length
    if ($PortableBytes -gt $MaxPortableBytes) {
        throw "Portable ZIP ($PortableBytes bytes) exceeds 35 MiB budget ($MaxPortableBytes bytes)."
    }
    [IO.File]::WriteAllText("$Portable.sha256", "$(Get-Sha256Lower $Portable)  $([IO.Path]::GetFileName($Portable))`n", [Text.UTF8Encoding]::new($false))
    Write-Sha256Manifest $Dist (Join-Path $Dist 'SHA256SUMS.txt')

    Write-Host "Built SWUCheckin.exe ($((Get-Item $BundledDesktop).Length) bytes) + swu-checkin.exe ($((Get-Item $BundledCli).Length) bytes)"
    Write-Host "Portable ZIP: $Portable ($PortableBytes bytes <= $MaxPortableBytes bytes)"
}
finally {
    foreach ($Name in $SavedEnv.Keys) {
        [Environment]::SetEnvironmentVariable($Name, $SavedEnv[$Name], 'Process')
    }
    Pop-Location
}
