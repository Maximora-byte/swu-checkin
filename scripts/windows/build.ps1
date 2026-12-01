[CmdletBinding()]
param(
    [string]$Python = 'python',
    [string]$Iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') { throw 'Build on Windows x64; PyInstaller does not cross-compile.' }
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$Build = Join-Path $Root 'build\windows'
$Dist = Join-Path $Root 'dist\windows'
$Metadata = Join-Path $Build 'metadata'
$SavedEnvironment = @{}
foreach ($Name in @('UV_PROJECT_ENVIRONMENT', 'PYTHONHASHSEED', 'SOURCE_DATE_EPOCH')) {
    $SavedEnvironment[$Name] = [Environment]::GetEnvironmentVariable($Name, 'Process')
}

function Assert-Exit([string]$Step) {
    if ($LASTEXITCODE -ne 0) { throw "$Step failed (exit $LASTEXITCODE)." }
}

Push-Location $Root
try {
    $UvVersion = (& uv --version)
    Assert-Exit 'uv version check'
    if ($UvVersion -notmatch '^uv 0\.12\.15(?:\s|$)') { throw 'Install uv 0.12.15 before building.' }
    $PythonPath = (& $Python -c 'import sys; print(sys.executable)')
    Assert-Exit 'Python resolution'
    & $PythonPath -c 'import struct, sys, tkinter; assert sys.version_info[:2] == (3, 13); assert struct.calcsize("P") == 8; tkinter.Tcl()'
    Assert-Exit 'Python 3.13 x64 / Tcl check'
    if (-not (Test-Path -LiteralPath $Iscc -PathType Leaf)) { throw 'Install Inno Setup 6.7.3, or pass -Iscc with its ISCC.exe path.' }
    # ISCC.exe has a placeholder FileVersion and /? omits the engine version.
    # Validate the actual compiler-engine banner after compiling below.
    $InnoVersion = '6.7.3'
    $Epoch = (& git log -1 --format=%ct)
    Assert-Exit 'Source timestamp lookup'
    $env:SOURCE_DATE_EPOCH = $Epoch
    $env:PYTHONHASHSEED = '0'
    $env:UV_PROJECT_ENVIRONMENT = Join-Path $Build 'venv'
    New-Item -ItemType Directory -Force -Path $Build | Out-Null
    # uv validates uv.lock against pyproject.toml and never rewrites the lock.
    & uv sync --locked --no-dev --no-editable --python $PythonPath
    Assert-Exit 'Locked production dependency installation'
    $BuildPython = Join-Path $env:UV_PROJECT_ENVIRONMENT 'Scripts\python.exe'
    # Build-only requirements are separate from the application's lock. packaging
    # is already installed from uv.lock; --no-deps prevents silently changing it.
    & uv pip install --python $BuildPython --no-deps `
        'pyinstaller==6.16.0' 'pyinstaller-hooks-contrib==2025.9' `
        'altgraph==0.17.4' 'pefile==2023.2.7' 'pywin32-ctypes==0.2.3' 'setuptools==80.9.0'
    Assert-Exit 'Pinned build tool installation'
    & uv pip check --python $BuildPython
    Assert-Exit 'Build environment dependency check'
    # Read-only diagnostic: print classifications only, never COM output, user
    # paths or exception strings. The frozen self-test below is still required.
    $QueryCheck = @'
import time
from uuid import uuid4
from swu_checkin.desktop_backend import DesktopBackend
from swu_checkin.desktop_errors import DesktopError
backend = DesktopBackend()
original = backend._system_command
def checked(executable, arguments):
    start = time.monotonic()
    result = original(executable, arguments)
    marker = result.stdout.strip()
    category = marker if marker in {"SWU_TASK_EXISTS", "SWU_TASK_ABSENT"} else "UNKNOWN"
    print(f"Local query: exit={result.returncode}, result={category}, stderr_present={bool(result.stderr)}, progress_xml={result.stderr.startswith('#< CLIXML')}, elapsed={time.monotonic()-start:.2f}s")
    return result
backend._system_command = checked
try:
    absent = backend._task_exists("SWUCheckin-SelfTest-" + uuid4().hex) is False
except DesktopError:
    print("Local task query: TASK_QUERY_FAILED")
    raise SystemExit(1) from None
if not absent:
    raise SystemExit("Local task query: unexpected existing random task")
print("Local task query: definite absence verified; no task created")
'@
    & $BuildPython -c $QueryCheck
    Assert-Exit 'Read-only native task query'

    if (Test-Path -LiteralPath $Metadata) { Remove-Item -LiteralPath $Metadata -Recurse -Force }
    & $BuildPython packaging/windows/build_metadata.py metadata $Root $Metadata
    Assert-Exit 'Build provenance generation'
    [IO.File]::WriteAllText((Join-Path $Metadata 'TOOLCHAIN.txt'), "${UvVersion}`nInno Setup ${InnoVersion}`nSOURCE_DATE_EPOCH=${Epoch}`n", [Text.UTF8Encoding]::new($false))
    $Version = (& $BuildPython -c 'from importlib.metadata import version; print(version("swu-checkin"))')
    Assert-Exit 'Application version lookup'
    if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw 'Installer requires a numeric major.minor.patch application version.' }
    # Remove old outputs so checksums cannot accidentally describe stale installers.
    if (Test-Path -LiteralPath $Dist) { Remove-Item -LiteralPath $Dist -Recurse -Force }
    & $BuildPython -m PyInstaller --noconfirm --clean --distpath $Dist `
        --workpath (Join-Path $Build 'pyinstaller') packaging/windows/swu-checkin.spec
    Assert-Exit 'PyInstaller build'
    $App = Join-Path $Dist 'SWUCheckin\SWUCheckin.exe'
    if (-not (Test-Path -LiteralPath $App -PathType Leaf)) { throw 'Frozen application was not produced.' }
    foreach ($Name in @('campus_scene.png', 'app_icon.png')) {
        $ExpectedAsset = Get-FileHash -LiteralPath (Join-Path $Root "src/swu_checkin/assets/$Name")
        $PackagedAsset = Get-FileHash -LiteralPath (Join-Path $Dist "SWUCheckin/_internal/swu_checkin/assets/$Name")
        if ($PackagedAsset.Hash -ne $ExpectedAsset.Hash) { throw "Frozen image differs from source: $Name" }
    }
    # Start-Process -PassThru avoids the windowed-executable asynchronous exit-code
    # behavior of PowerShell. This exercises only synthetic offline resources.
    $Smoke = Start-Process -FilePath $App -ArgumentList '--self-test' -WindowStyle Hidden -PassThru
    if (-not $Smoke.WaitForExit(180000)) {
        $Smoke.Kill()
        throw 'Frozen offline self-test timed out.'
    }
    $Smoke.Refresh()
    if ($Smoke.ExitCode -ne 0) { throw "Frozen offline self-test failed (exit $($Smoke.ExitCode))." }
    $VersionInfo = [Diagnostics.FileVersionInfo]::GetVersionInfo($App)
    if ($VersionInfo.CompanyName -ne 'MatchAll' -or $VersionInfo.ProductVersion -ne $Version) {
        throw 'Frozen application developer or version metadata mismatch.'
    }
    & $BuildPython packaging/windows/build_metadata.py manifest `
        (Join-Path $Dist 'SWUCheckin') (Join-Path $Dist 'SWUCheckin\SHA256SUMS.txt')
    Assert-Exit 'Application checksum manifest'
    $InnoOutput = & $Iscc "/DAppVersion=$Version" "/DSourceRoot=$Root" "/DOutputRoot=$Dist" packaging/windows/installer.iss 2>&1
    $InnoExitCode = $LASTEXITCODE
    $InnoOutput | ForEach-Object { Write-Host $_ }
    if ($InnoExitCode -ne 0) { throw "Inno Setup compilation failed (exit $InnoExitCode)." }
    if (($InnoOutput | Out-String) -notmatch 'Compiler engine version:.*\b6\.7\.3\b') {
        throw 'The compiled installer did not use Inno Setup 6.7.3.'
    }
    $Installer = Join-Path $Dist "SWUCheckin-$Version-win-x64-Setup.exe"
    if (-not (Test-Path -LiteralPath $Installer -PathType Leaf)) { throw 'Installer was not produced.' }
    Copy-Item -LiteralPath (Join-Path $Metadata 'BUILD-INFO.json') -Destination $Dist
    Copy-Item -LiteralPath (Join-Path $Metadata 'LICENSE-INVENTORY.json') -Destination $Dist
    Copy-Item -LiteralPath (Join-Path $Metadata 'TOOLCHAIN.txt') -Destination $Dist
    # The portable ZIP wraps the very same tested onedir app. It adds standalone
    # instructions/provenance and its own payload manifest without changing the
    # installer input, storage location, permissions, or executable behavior.
    $Portable = Join-Path $Dist "SWUCheckin-$Version-win-x64-Portable.zip"
    & $BuildPython packaging/windows/portable.py (Join-Path $Dist 'SWUCheckin') $Portable
    Assert-Exit 'Portable ZIP packaging'
    $PortableHash = (Get-FileHash -LiteralPath $Portable -Algorithm SHA256).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText("$Portable.sha256", "$PortableHash  $([IO.Path]::GetFileName($Portable))`n", [Text.UTF8Encoding]::new($false))
    & $BuildPython packaging/windows/build_metadata.py manifest $Dist (Join-Path $Dist 'SHA256SUMS.txt')
    Assert-Exit 'Distribution checksum manifest'
    Write-Host "Built and offline-smoke-tested: $Installer"
    Write-Host "Packaged for separate extracted-ZIP smoke: $Portable"
    Write-Host 'The installer is unsigned. No installation, account request, task registration or release was performed.'
}
finally {
    foreach ($Name in $SavedEnvironment.Keys) {
        [Environment]::SetEnvironmentVariable($Name, $SavedEnvironment[$Name], 'Process')
    }
    Pop-Location
}
