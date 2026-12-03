# Build dual-ABI Android JNI libraries and UniFFI Kotlin bindings from swu-android-ffi.
[CmdletBinding()]
param(
    [ValidateSet('debug', 'release')]
    [string]$Profile = 'debug',
    [switch]$Offline
)

$ErrorActionPreference = 'Stop'

function Resolve-NdkPath([string]$RepoRoot) {
    $candidates = New-Object System.Collections.Generic.List[string]
    if (-not [string]::IsNullOrWhiteSpace($env:ANDROID_NDK_HOME)) {
        $candidates.Add($env:ANDROID_NDK_HOME)
    }
    foreach ($sdkVar in @($env:ANDROID_HOME, $env:ANDROID_SDK_ROOT)) {
        if (-not [string]::IsNullOrWhiteSpace($sdkVar)) {
            $ndkRoot = Join-Path $sdkVar 'ndk'
            if (Test-Path -LiteralPath $ndkRoot) {
                $preferred = Join-Path $ndkRoot '28.2.13676358'
                if (Test-Path -LiteralPath $preferred) { $candidates.Add($preferred) }
                foreach ($dir in (Get-ChildItem -LiteralPath $ndkRoot -Directory | Sort-Object Name -Descending)) {
                    $candidates.Add($dir.FullName)
                }
            }
        }
    }
    $parentRoot = Split-Path -Parent $RepoRoot
    foreach ($localSdk in @(
        (Join-Path $RepoRoot '.local-tools/android-sdk'),
        (Join-Path $parentRoot 'swu-checkin/.local-tools/android-sdk')
    )) {
        $ndkRoot = Join-Path $localSdk 'ndk'
        if (Test-Path -LiteralPath $ndkRoot) {
            $preferred = Join-Path $ndkRoot '28.2.13676358'
            if (Test-Path -LiteralPath $preferred) { $candidates.Add($preferred) }
            foreach ($dir in (Get-ChildItem -LiteralPath $ndkRoot -Directory | Sort-Object Name -Descending)) {
                $candidates.Add($dir.FullName)
            }
        }
    }
    foreach ($candidate in $candidates) {
        if (-not [string]::IsNullOrWhiteSpace($candidate) -and (Test-Path -LiteralPath (Join-Path $candidate 'source.properties'))) {
            return (Resolve-Path -LiteralPath $candidate).Path
        }
    }
    throw 'Android NDK not found. Set ANDROID_NDK_HOME or install NDK under ANDROID_HOME/ndk.'
}

function Resolve-Readelf([string]$NdkHome) {
    $found = Get-ChildItem -Path (Join-Path $NdkHome 'toolchains/llvm/prebuilt') -Filter 'llvm-readelf.exe' -Recurse -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($found) { return $found.FullName }
    $cmd = Get-Command 'llvm-readelf' -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $cmd2 = Get-Command 'readelf' -ErrorAction SilentlyContinue
    if ($cmd2) { return $cmd2.Source }
    throw "llvm-readelf not found under $NdkHome or PATH."
}

function Invoke-Checked([string]$Exe, [string[]]$CommandArgs) {
    & $Exe @CommandArgs
    if ($LASTEXITCODE -ne 0) {
        throw "Command failed ($LASTEXITCODE): $Exe $($CommandArgs -join ' ')"
    }
}

$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
$ndkHome = Resolve-NdkPath $repoRoot
$readelf = Resolve-Readelf $ndkHome

$generatedRoot = Join-Path $repoRoot 'android/app/build/generated/uniffi'
$jniDir = Join-Path $generatedRoot 'jniLibs'
$kotlinDir = Join-Path $generatedRoot 'kotlin'

if (Test-Path -LiteralPath $jniDir) { Remove-Item -LiteralPath $jniDir -Recurse -Force }
if (Test-Path -LiteralPath $kotlinDir) { Remove-Item -LiteralPath $kotlinDir -Recurse -Force }
$null = New-Item -ItemType Directory -Path $jniDir -Force
$null = New-Item -ItemType Directory -Path $kotlinDir -Force

$rustFlagsValue = '-C link-arg=-Wl,-z,max-page-size=16384'
$savedEnv = @{
    ANDROID_NDK_HOME = [Environment]::GetEnvironmentVariable('ANDROID_NDK_HOME', 'Process')
    CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS = [Environment]::GetEnvironmentVariable('CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS', 'Process')
    CARGO_TARGET_X86_64_LINUX_ANDROID_RUSTFLAGS = [Environment]::GetEnvironmentVariable('CARGO_TARGET_X86_64_LINUX_ANDROID_RUSTFLAGS', 'Process')
    RUSTFLAGS = [Environment]::GetEnvironmentVariable('RUSTFLAGS', 'Process')
}

Push-Location -LiteralPath $repoRoot
try {
    $env:ANDROID_NDK_HOME = $ndkHome
    $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS = $rustFlagsValue
    $env:CARGO_TARGET_X86_64_LINUX_ANDROID_RUSTFLAGS = $rustFlagsValue
    if ($savedEnv.RUSTFLAGS) {
        # Keep host proc-macro builds clean while preserving Android link flags per target.
        Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue
    }

    $featureArgs = @()
    if ($Profile -eq 'debug') {
        $featureArgs = @('--features', 'synthetic-test')
    }
    $offlineArgs = @()
    if ($Offline) {
        $offlineArgs = @('--offline')
    }

    Write-Host "Building Android JNI libraries (profile=$Profile, NDK=$ndkHome)..."
    $ndkArgs = @('+1.89.0', 'ndk', '--platform', '24', '-t', 'arm64-v8a', '-t', 'x86_64', '-o', $jniDir, 'build', '--release', '--locked') + $offlineArgs + @('--package', 'swu-android-ffi') + $featureArgs
    Invoke-Checked 'cargo' $ndkArgs

    Write-Host "Building unstripped host library for UniFFI Kotlin bindings..."
    $hostArgs = @('+1.89.0', 'build', '--locked') + $offlineArgs + @('--package', 'swu-android-ffi') + $featureArgs
    Invoke-Checked 'cargo' $hostArgs

    $metaJson = & cargo +1.89.0 metadata --no-deps --format-version 1 --locked @offlineArgs
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed.' }
    $targetDir = ($metaJson | ConvertFrom-Json).target_directory
    $hostLib = Join-Path $targetDir 'debug/swu_android_ffi.dll'
    if (-not (Test-Path -LiteralPath $hostLib)) {
        throw "Host cdylib missing at $hostLib"
    }

    $bindgenManifest = Join-Path $repoRoot 'android/bindgen/Cargo.toml'
    $uniffiConfig = Join-Path $repoRoot 'crates/swu-android-ffi/uniffi.toml'
    $bindgenArgs = @('+1.89.0', 'run', '--locked') + $offlineArgs + @('--manifest-path', $bindgenManifest, '--', 'generate', '--library', $hostLib, '--language', 'kotlin', '--config', $uniffiConfig, '--out-dir', $kotlinDir, '--no-format')
    Invoke-Checked 'cargo' $bindgenArgs

    $kotlinOut = Join-Path $kotlinDir 'io/github/maximorabyte/swucheckin/bindings/swu_android_ffi.kt'
    if (-not (Test-Path -LiteralPath $kotlinOut)) {
        throw "Expected Kotlin bindings missing: $kotlinOut"
    }
    $kotlinSource = Get-Content -LiteralPath $kotlinOut -Raw -Encoding utf8
    if ($Profile -eq 'release') {
        if ($kotlinSource -match 'newSynthetic|debugLockTryOnce|debugLockHold|debugLockRelease') {
            throw 'Release Kotlin bindings unexpectedly contain synthetic-test hooks!'
        }
    } else {
        foreach ($symbol in @('newSynthetic', 'debugLockTryOnce', 'debugLockHold', 'debugLockRelease')) {
            if ($kotlinSource -notmatch [regex]::Escape($symbol)) {
                throw "Debug Kotlin bindings missing expected synthetic-test symbol: $symbol"
            }
        }
    }

    $abiTargets = @{
        'arm64-v8a' = 'AArch64'
        'x86_64' = 'X86-64'
    }
    foreach ($abi in @('arm64-v8a', 'x86_64')) {
        $soPath = Join-Path $jniDir "$abi/libswu_android_ffi.so"
        if (-not (Test-Path -LiteralPath $soPath)) {
            throw "Missing compiled JNI library: $soPath"
        }
        $size = (Get-Item -LiteralPath $soPath).Length
        Write-Host "`n[$abi] $soPath ($size bytes)"

        $header = (& $readelf -h $soPath) -join "`n"
        if ($LASTEXITCODE -ne 0) { throw "readelf -h failed for $soPath" }
        if ($header -notmatch $abiTargets[$abi]) {
            throw "ELF machine mismatch for $soPath (expected $($abiTargets[$abi]))"
        }

        $segments = & $readelf -lW $soPath
        if ($LASTEXITCODE -ne 0) { throw "readelf -lW failed for $soPath" }
        $segments | ForEach-Object { Write-Host $_ }
        $loadCount = 0
        foreach ($line in $segments) {
            if ($line.TrimStart() -match '^LOAD\s+') {
                $loadCount++
                $tokens = ($line.Trim() -split '\s+')
                $offset = [Convert]::ToUInt64($tokens[1], 16)
                $vaddr = [Convert]::ToUInt64($tokens[2], 16)
                $align = [Convert]::ToUInt64($tokens[-1], 16)
                if ($align -lt 0x4000 -or ($offset % 16384) -ne ($vaddr % 16384)) {
                    throw "ELF LOAD segment in $soPath is not 16 KiB aligned: $line"
                }
            }
        }
        if ($loadCount -eq 0) {
            throw "No PT_LOAD segments found in $soPath"
        }

        $dynamic = (& $readelf -d $soPath) -join "`n"
        if ($LASTEXITCODE -ne 0) { throw "readelf -d failed for $soPath" }
        if ($dynamic -match 'onnxruntime|libpython|chaquopy') {
            throw "Forbidden dynamic dependency found in $soPath"
        }

        if ($Profile -eq 'release') {
            $dynSyms = (& $readelf --dyn-syms -W $soPath) -join "`n"
            if ($LASTEXITCODE -ne 0) { throw "readelf --dyn-syms failed for $soPath" }
            if ($dynSyms -match 'debug_lock_|new_synthetic|synthetic_') {
                throw "Release ELF $soPath exposes synthetic-test symbols!"
            }
        }
    }

    Write-Host "`nSuccessfully built and verified swu_android_ffi ($Profile)."
} finally {
    Pop-Location
    foreach ($key in $savedEnv.Keys) {
        [Environment]::SetEnvironmentVariable($key, $savedEnv[$key], 'Process')
    }
}
