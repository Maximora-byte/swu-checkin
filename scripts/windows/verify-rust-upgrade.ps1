[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$PortableZip,
    [string]$SetupExe = '',
    [string]$ExpectedVersion = '',
    [string]$ScratchDir = ''
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if ([System.Environment]::OSVersion.Platform -ne [System.PlatformID]::Win32NT) {
    throw 'Windows only: verify-rust-upgrade.ps1 must run on Windows.'
}

if ([string]::IsNullOrWhiteSpace($PortableZip) -or -not (Test-Path -LiteralPath $PortableZip -PathType Leaf)) {
    throw "Portable ZIP not found or is not a regular file: $PortableZip"
}
$ZipItem = Get-Item -LiteralPath $PortableZip -Force
if (($ZipItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
    throw "Portable ZIP must not be a symlink or reparse point: $PortableZip"
}
if ($ZipItem.Length -le 0) {
    throw "Portable ZIP is empty: $PortableZip"
}
$ResolvedZip = $ZipItem.FullName

if (-not [string]::IsNullOrWhiteSpace($SetupExe)) {
    if (-not (Test-Path -LiteralPath $SetupExe -PathType Leaf)) {
        throw "Setup executable not found or is not a regular file: $SetupExe"
    }
    $SetupItem = Get-Item -LiteralPath $SetupExe -Force
    if (($SetupItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
        throw "Setup executable must not be a symlink or reparse point: $SetupExe"
    }
    if ($SetupItem.Length -le 0) {
        throw "Setup executable is empty: $SetupExe"
    }
}

Add-Type -AssemblyName System.IO.Compression.FileSystem

function Assert-SafeRelativePath {
    param([Parameter(Mandatory = $true)][string]$Name)

    if ([string]::IsNullOrWhiteSpace($Name) -or $Name.Contains('\') -or $Name.Contains(':') -or
        [IO.Path]::IsPathRooted($Name) -or $Name.IndexOf([char]0) -ge 0) {
        throw "Unsafe relative payload path: $Name"
    }
    foreach ($Part in $Name.Split([char]'/')) {
        if ($Part -in @('', '.', '..') -or $Part.EndsWith('.') -or $Part.EndsWith(' ')) {
            throw "Unsafe relative payload path: $Name"
        }
    }
}

function Read-ChecksumManifest {
    param([Parameter(Mandatory = $true)][string]$Path)

    $Utf8NoBom = [Text.UTF8Encoding]::new($false)
    $Hashes = [Collections.Generic.Dictionary[string, string]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($Line in [IO.File]::ReadAllLines($Path, $Utf8NoBom)) {
        if ($Line -notmatch '^([a-fA-F0-9]{64})  (.+)$') {
            throw "Malformed SHA256 manifest entry in ${Path}: $Line"
        }
        $Hash = $Matches[1].ToLowerInvariant()
        $Name = $Matches[2]
        Assert-SafeRelativePath -Name $Name
        if ($Hashes.ContainsKey($Name)) {
            throw "Duplicate manifest path: $Name"
        }
        $Hashes.Add($Name, $Hash)
    }
    if ($Hashes.Count -eq 0) {
        throw 'SHA256SUMS.txt is empty.'
    }
    return ,$Hashes
}

function Assert-RegularFile {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][string]$Label
    )

    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "Missing required file ($Label): $Path"
    }
    $Item = Get-Item -LiteralPath $Path -Force
    if (($Item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
        throw "Required file must not be a symlink or reparse point ($Label): $Path"
    }
    if ($Item.Length -le 0) {
        throw "Required file is empty ($Label): $Path"
    }
}

function Invoke-IsolatedProcess {
    param(
        [Parameter(Mandatory = $true)][string]$FileName,
        [Parameter(Mandatory = $true)][string]$Arguments,
        [Parameter(Mandatory = $true)][string]$WorkingDirectory,
        [Parameter(Mandatory = $true)][string]$LocalAppData,
        [Parameter(Mandatory = $true)][string]$RoamingAppData,
        [Parameter(Mandatory = $true)][string]$ProfileDir,
        [Parameter(Mandatory = $true)][string]$TempDir,
        [Parameter(Mandatory = $true)][int]$TimeoutSeconds,
        [Parameter(Mandatory = $true)][string]$Label
    )

    $Psi = [Diagnostics.ProcessStartInfo]::new()
    $Psi.FileName = $FileName
    $Psi.Arguments = $Arguments
    $Psi.WorkingDirectory = $WorkingDirectory
    $Psi.UseShellExecute = $false
    $Psi.CreateNoWindow = $true
    $Psi.RedirectStandardOutput = $true
    $Psi.RedirectStandardError = $true

    foreach ($Key in @($Psi.Environment.Keys)) {
        if ($Key -match '^(SWUDK_|SWU_|ORT_DYLIB_PATH$|PYTHON|UV_|VIRTUAL_ENV|CONDA|_PYI_|PYINSTALLER)') {
            $Psi.Environment.Remove($Key) | Out-Null
        }
    }
    $Psi.Environment['PATH'] = "$env:SystemRoot\System32;$env:SystemRoot"
    $Psi.Environment['LOCALAPPDATA'] = $LocalAppData
    $Psi.Environment['APPDATA'] = $RoamingAppData
    $Psi.Environment['USERPROFILE'] = $ProfileDir
    $Psi.Environment['HOME'] = $ProfileDir
    $DriveRoot = [IO.Path]::GetPathRoot($ProfileDir).TrimEnd('\')
    if (-not [string]::IsNullOrEmpty($DriveRoot)) {
        $Psi.Environment['HOMEDRIVE'] = $DriveRoot
        $Psi.Environment['HOMEPATH'] = $ProfileDir.Substring($DriveRoot.Length)
    }
    $Psi.Environment['TEMP'] = $TempDir
    $Psi.Environment['TMP'] = $TempDir

    $Process = [Diagnostics.Process]::Start($Psi)
    if ($null -eq $Process) {
        throw "Failed to start $Label."
    }
    try {
        $OutTask = $Process.StandardOutput.ReadToEndAsync()
        $ErrTask = $Process.StandardError.ReadToEndAsync()
        if (-not $Process.WaitForExit($TimeoutSeconds * 1000)) {
            try {
                if ($PSVersionTable.PSVersion.Major -ge 7) {
                    $Process.Kill($true)
                }
                else {
                    $Process.Kill()
                }
            }
            catch {
            }
            throw "$Label timed out after $TimeoutSeconds seconds."
        }
        $Process.WaitForExit()
        $Process.Refresh()
        $StdOut = $OutTask.GetAwaiter().GetResult()
        $StdErr = $ErrTask.GetAwaiter().GetResult()
        if ($Process.ExitCode -ne 0) {
            throw "$Label failed with exit code $($Process.ExitCode). stderr: $StdErr"
        }
        return [pscustomobject]@{
            ExitCode = $Process.ExitCode
            StdOut   = $StdOut
            StdErr   = $StdErr
        }
    }
    finally {
        $Process.Dispose()
    }
}

$ScratchBase = if ([string]::IsNullOrWhiteSpace($ScratchDir)) {
    if (-not [string]::IsNullOrWhiteSpace($env:TEMP)) { $env:TEMP } else { [IO.Path]::GetTempPath() }
}
else {
    New-Item -ItemType Directory -Force -Path $ScratchDir | Out-Null
    (Resolve-Path -LiteralPath $ScratchDir).Path
}
$Sandbox = Join-Path $ScratchBase ('swu-rust-upgrade-' + [Guid]::NewGuid().ToString('N'))
$ExtractDir = Join-Path $Sandbox 'Extracted 中文路径'
$AppDir = Join-Path $ExtractDir 'SWUCheckin'
$ProfileDir = Join-Path $Sandbox 'Isolated Profile'
$LocalData = Join-Path $ProfileDir 'LocalAppData'
$RoamingData = Join-Path $ProfileDir 'AppData'
$TempDir = Join-Path $Sandbox 'Temp'
$WorkDir = Join-Path $Sandbox 'Work'

New-Item -ItemType Directory -Force -Path $Sandbox, $ExtractDir, $ProfileDir, $LocalData, $RoamingData, $TempDir, $WorkDir | Out-Null

try {
    # 1. Validate archive structure and extract into a Chinese-character path.
    $Zip = [IO.Compression.ZipFile]::OpenRead($ResolvedZip)
    try {
        $SeenEntries = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
        foreach ($Entry in $Zip.Entries) {
            if ([string]::IsNullOrWhiteSpace($Entry.FullName) -or $Entry.FullName.Contains(':') -or
                $Entry.FullName.IndexOf([char]0) -ge 0) {
                throw "Unsafe ZIP entry path: $($Entry.FullName)"
            }
            $Normalized = $Entry.FullName.Replace('\', '/')
            $IsDirEntry = $Normalized.EndsWith('/')
            $Name = $Normalized.TrimEnd('/')
            Assert-SafeRelativePath -Name $Name
            if (($Name -cne 'SWUCheckin' -and -not $Name.StartsWith('SWUCheckin/', [StringComparison]::Ordinal)) -or
                -not $SeenEntries.Add($Name) -or (($Entry.ExternalAttributes -shr 16) -band 0xf000) -eq 0xa000) {
                throw "ZIP must contain a single SWUCheckin root, safe unique paths, and no symlinks: $($Entry.FullName)"
            }
            if ($Name -ceq 'SWUCheckin' -and -not $IsDirEntry) {
                throw 'ZIP SWUCheckin root entry is not a directory.'
            }
        }
        if ($SeenEntries.Count -eq 0) {
            throw 'Portable ZIP is empty.'
        }
    }
    finally {
        $Zip.Dispose()
    }

    [IO.Compression.ZipFile]::ExtractToDirectory($ResolvedZip, $ExtractDir)

    # 2. Verify required payload files and single onnxruntime.dll.
    $RequiredRelativePaths = @(
        'SWUCheckin.exe',
        'swu-checkin.exe',
        'onnxruntime.dll',
        'ocr\common_old.onnx',
        'ocr\charset.json',
        'ocr\ocr-manifest.json',
        'LICENSE',
        'BUILD-INFO.json',
        'LICENSE-INVENTORY.json',
        'SHA256SUMS.txt'
    )
    foreach ($RelPath in $RequiredRelativePaths) {
        Assert-RegularFile -Path (Join-Path $AppDir $RelPath) -Label $RelPath
    }

    $OrtDlls = @(Get-ChildItem -LiteralPath $AppDir -Recurse -Force -Filter 'onnxruntime.dll' -File)
    if ($OrtDlls.Count -ne 1) {
        throw "Expected exactly 1 onnxruntime.dll in extracted SWUCheckin directory, found $($OrtDlls.Count)."
    }

    # 3. Verify SHA256SUMS.txt covers extracted SWUCheckin\ payload without tampering.
    $ManifestPath = Join-Path $AppDir 'SHA256SUMS.txt'
    $Hashes = Read-ChecksumManifest -Path $ManifestPath
    if ($Hashes.ContainsKey('SHA256SUMS.txt')) {
        throw 'SHA256SUMS.txt must not hash itself.'
    }

    $ResolvedAppDir = (Resolve-Path -LiteralPath $AppDir).Path
    $AppDirPrefix = $ResolvedAppDir.TrimEnd('\') + '\'
    foreach ($Entry in $Hashes.GetEnumerator()) {
        $TargetPath = Join-Path $ResolvedAppDir ($Entry.Key -replace '/', '\')
        if (-not (Test-Path -LiteralPath $TargetPath -PathType Leaf)) {
            throw "SHA256SUMS.txt references missing file: $($Entry.Key)"
        }
        $TargetItem = Get-Item -LiteralPath $TargetPath -Force
        if (($TargetItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
            throw "Extracted payload file must not be a symlink/reparse point: $($Entry.Key)"
        }
        $ResolvedTarget = (Resolve-Path -LiteralPath $TargetPath).Path
        if (-not $ResolvedTarget.StartsWith($AppDirPrefix, [StringComparison]::OrdinalIgnoreCase)) {
            throw "Manifest entry escaped SWUCheckin root: $($Entry.Key)"
        }
        $ActualHash = (Get-FileHash -LiteralPath $TargetPath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($ActualHash -ne $Entry.Value) {
            throw "SHA-256 mismatch for $($Entry.Key): expected $($Entry.Value), got $ActualHash"
        }
    }

    $ExtractedFiles = @(Get-ChildItem -LiteralPath $ResolvedAppDir -Recurse -Force -File |
        Where-Object { [IO.Path]::GetFullPath($_.FullName) -ne [IO.Path]::GetFullPath($ManifestPath) })
    if ($ExtractedFiles.Count -ne $Hashes.Count) {
        throw "Extracted file count ($($ExtractedFiles.Count)) differs from SHA256SUMS.txt entry count ($($Hashes.Count))."
    }

    # 4. Verify BUILD-INFO.json metadata.
    $Utf8NoBom = [Text.UTF8Encoding]::new($false)
    $BuildInfo = [IO.File]::ReadAllText((Join-Path $AppDir 'BUILD-INFO.json'), $Utf8NoBom) | ConvertFrom-Json
    if ($null -eq $BuildInfo.PSObject.Properties['ocr_bundled'] -or $BuildInfo.ocr_bundled -isnot [bool] -or -not $BuildInfo.ocr_bundled) {
        throw 'BUILD-INFO.json must set ocr_bundled = true.'
    }
    if (-not [string]::IsNullOrWhiteSpace($ExpectedVersion)) {
        if ($null -eq $BuildInfo.PSObject.Properties['application_version'] -or
            [string]$BuildInfo.application_version -cne $ExpectedVersion) {
            throw "BUILD-INFO.json application_version mismatch: expected '$ExpectedVersion', got '$($BuildInfo.application_version)'."
        }
    }

    # 5. Verify LICENSE-INVENTORY.json completeness and required components.
    $Inventory = [IO.File]::ReadAllText((Join-Path $AppDir 'LICENSE-INVENTORY.json'), $Utf8NoBom) | ConvertFrom-Json
    if ($null -eq $Inventory.PSObject.Properties['missing'] -or $null -eq $Inventory.missing -or @($Inventory.missing).Count -ne 0) {
        throw 'LICENSE-INVENTORY.json has missing license entries.'
    }
    if ($null -eq $Inventory.PSObject.Properties['components']) {
        throw 'LICENSE-INVENTORY.json is missing components.'
    }
    $ComponentNames = @($Inventory.components | ForEach-Object { [string]$_.name })
    if ($ComponentNames -cnotcontains 'Microsoft.ML.OnnxRuntime') {
        throw 'LICENSE-INVENTORY.json must include Microsoft.ML.OnnxRuntime.'
    }
    if ($ComponentNames -cnotcontains 'ddddocr') {
        throw 'LICENSE-INVENTORY.json must include ddddocr.'
    }

    # 6. Verify PE version resource CompanyName == MatchAll.
    $AppExe = Join-Path $AppDir 'SWUCheckin.exe'
    $CliExe = Join-Path $AppDir 'swu-checkin.exe'
    $VersionInfo = [Diagnostics.FileVersionInfo]::GetVersionInfo($AppExe)
    if ($VersionInfo.CompanyName -cne 'MatchAll') {
        throw "SWUCheckin.exe CompanyName mismatch: expected 'MatchAll', got '$($VersionInfo.CompanyName)'."
    }

    # 7. Run isolated SWUCheckin.exe --self-test without touching host LOCALAPPDATA or tasks.
    $null = Invoke-IsolatedProcess `
        -FileName $AppExe `
        -Arguments '--self-test' `
        -WorkingDirectory $WorkDir `
        -LocalAppData $LocalData `
        -RoamingAppData $RoamingData `
        -ProfileDir $ProfileDir `
        -TempDir $TempDir `
        -TimeoutSeconds 180 `
        -Label 'SWUCheckin.exe --self-test'

    if (@(Get-ChildItem -LiteralPath $LocalData -Recurse -Force -File).Count -ne 0) {
        throw 'SWUCheckin.exe --self-test unexpectedly wrote files into isolated LOCALAPPDATA.'
    }

    # 8. Run isolated swu-checkin.exe offline CLI checks.
    $null = Invoke-IsolatedProcess `
        -FileName $CliExe `
        -Arguments '--help' `
        -WorkingDirectory $WorkDir `
        -LocalAppData $LocalData `
        -RoamingAppData $RoamingData `
        -ProfileDir $ProfileDir `
        -TempDir $TempDir `
        -TimeoutSeconds 30 `
        -Label 'swu-checkin.exe --help'

    $null = Invoke-IsolatedProcess `
        -FileName $CliExe `
        -Arguments '--version' `
        -WorkingDirectory $WorkDir `
        -LocalAppData $LocalData `
        -RoamingAppData $RoamingData `
        -ProfileDir $ProfileDir `
        -TempDir $TempDir `
        -TimeoutSeconds 30 `
        -Label 'swu-checkin.exe --version'

    $MissingStatusFile = Join-Path $Sandbox 'nonexistent-status.json'
    $null = Invoke-IsolatedProcess `
        -FileName $CliExe `
        -Arguments ('status --file "{0}"' -f $MissingStatusFile) `
        -WorkingDirectory $WorkDir `
        -LocalAppData $LocalData `
        -RoamingAppData $RoamingData `
        -ProfileDir $ProfileDir `
        -TempDir $TempDir `
        -TimeoutSeconds 30 `
        -Label 'swu-checkin.exe status --file <nonexistent>'

    if (@(Get-ChildItem -LiteralPath $LocalData -Recurse -Force -File).Count -ne 0) {
        throw 'Offline CLI checks unexpectedly wrote files into isolated LOCALAPPDATA.'
    }

    # 9. Verify optional Setup.exe if provided.
    if (-not [string]::IsNullOrWhiteSpace($SetupExe)) {
        Write-Host "Verified Setup executable: $SetupExe ($((Get-Item -LiteralPath $SetupExe).Length) bytes)"
    }

    Write-Host 'Rust Windows upgrade preflight checks passed (isolated sandbox, Chinese extraction path, OCR assets, SHA256SUMS, BUILD-INFO, LICENSE-INVENTORY, CompanyName=MatchAll, --self-test, and CLI offline commands).'
}
finally {
    if (Test-Path -LiteralPath $Sandbox) {
        try {
            Remove-Item -LiteralPath $Sandbox -Recurse -Force
        }
        catch {
            Write-Warning "Failed to clean up isolated scratch directory ${Sandbox}: $($_.Exception.Message)"
        }
    }
}
