#Requires -Version 5.1
<#
.SYNOPSIS
    Safe installer and uninstaller for notchi-win on Windows 10/11.

.DESCRIPTION
    Installs notchi-win.exe and notchi-hook.exe into a cmd.exe-metacharacter-safe
    per-user directory (default: %LOCALAPPDATA%\Programs\NotchiWin), verifies SHA-256
    checksums, copies GPL-3.0-only LICENSE and THIRD_PARTY_NOTICES.md, runs
    `notchi-win.exe install-hooks`, and optionally creates a Start Menu shortcut
    and/or HKCU Run autostart entry.

    Use -Uninstall to cleanly remove hooks (preserving all other user hooks),
    autostart entry, Start Menu shortcut, and installed binaries.
#>
[CmdletBinding(DefaultParameterSetName = 'Install')]
param(
    [Parameter(ParameterSetName = 'Install')]
    [string]$SourceDir = $PSScriptRoot,

    [string]$InstallDir = '',

    [Parameter(ParameterSetName = 'Install')]
    [string]$ChecksumFile = '',

    [Parameter(ParameterSetName = 'Install')]
    [string]$ExpectedWinSha256 = '',

    [Parameter(ParameterSetName = 'Install')]
    [string]$ExpectedHookSha256 = '',

    [Parameter(ParameterSetName = 'Install')]
    [switch]$SkipChecksumVerification,

    [Parameter(ParameterSetName = 'Install')]
    [ValidateSet('auto', 'v1', 'v2')]
    [string]$OpenCodeVersion = 'auto',

    [Parameter(ParameterSetName = 'Install')]
    [switch]$SkipHooks,

    [Parameter(ParameterSetName = 'Install')]
    [switch]$CreateStartMenuShortcut,

    [Parameter(ParameterSetName = 'Install')]
    [switch]$EnableAutostart,

    [Parameter(ParameterSetName = 'Uninstall', Mandatory = $true)]
    [switch]$Uninstall,

    [Parameter(ParameterSetName = 'Uninstall')]
    [switch]$PurgeData
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# Must match FORBIDDEN_HOOK_PATH_CHARS in crates/notchi-agents/src/antigravity/installer.rs
# so Antigravity's `cmd /c` hook execution is free of batch/shell metacharacter injection.
$ForbiddenHookChars = @('%', '&', '<', '>', '|', '^', '!', '(', ')', '"', ';', "`r", "`n", [char]0)

$RunRegPath = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$RunRegName = 'NotchiWin'
$ManagedFiles = @(
    'notchi-win.exe',
    'notchi-hook.exe',
    'LICENSE',
    'THIRD_PARTY_NOTICES.md'
)

function Assert-SafeHookPath {
    param([Parameter(Mandatory = $true)][string]$PathValue)

    if ([string]::IsNullOrWhiteSpace($PathValue)) {
        throw 'Installation path must not be empty.'
    }
    if (-not [System.IO.Path]::IsPathRooted($PathValue)) {
        throw "Installation path must be absolute: $PathValue"
    }
    foreach ($ch in $ForbiddenHookChars) {
        if ($PathValue.Contains($ch)) {
            $display = if ($ch -eq [char]0) { '\0' } elseif ($ch -eq "`r") { '\r' } elseif ($ch -eq "`n") { '\n' } else { [string]$ch }
            throw "Path contains forbidden cmd.exe metacharacter '$display': $PathValue`nChoose a path without % & < > | ^ ! ( ) `" ; (for example: `$env:LOCALAPPDATA\Programs\NotchiWin)."
        }
    }
    $trimmed = $PathValue.TrimEnd('\', '/')
    $root = [System.IO.Path]::GetPathRoot($PathValue).TrimEnd('\', '/')
    if ($trimmed.Equals($root, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "Refusing to use drive root as installation directory: $PathValue"
    }
}

function Get-NormalizedSha256 {
    param([Parameter(Mandatory = $true)][string]$FilePath)
    return (Get-FileHash -Algorithm SHA256 -LiteralPath $FilePath).Hash.ToLowerInvariant()
}

function Read-ChecksumManifest {
    param([Parameter(Mandatory = $true)][string]$ManifestPath)

    $map = @{}
    foreach ($rawLine in (Get-Content -LiteralPath $ManifestPath -Encoding UTF8)) {
        $line = $rawLine.Trim().TrimStart([char]0xFEFF)
        if ([string]::IsNullOrWhiteSpace($line) -or $line.StartsWith('#')) {
            continue
        }
        # Matches standard `sha256sum` output: "<64-hex>  <filename>" or "<64-hex> *<filename>"
        if ($line -match '^([0-9a-fA-F]{64})\s+\*?(.+)$') {
            $hash = $Matches[1].ToLowerInvariant()
            $name = [System.IO.Path]::GetFileName($Matches[2].Trim())
            $map[$name.ToLowerInvariant()] = $hash
        }
    }
    return $map
}

function Verify-ExpectedHash {
    param(
        [Parameter(Mandatory = $true)][string]$FilePath,
        [Parameter(Mandatory = $true)][string]$Label,
        [string]$ExpectedHex
    )

    $actual = Get-NormalizedSha256 -FilePath $FilePath
    if ([string]::IsNullOrWhiteSpace($ExpectedHex)) {
        return $actual
    }
    $normalizedExpected = $ExpectedHex.Trim().ToLowerInvariant()
    if ($normalizedExpected -notmatch '^[0-9a-f]{64}$') {
        throw "Invalid SHA-256 format provided for ${Label}: $ExpectedHex"
    }
    if ($actual -ne $normalizedExpected) {
        throw "SHA-256 mismatch for ${Label}!`n  Expected: $normalizedExpected`n  Actual:   $actual"
    }
    Write-Host "[OK] SHA-256 verified for ${Label}: $actual"
    return $actual
}

function Stop-InstalledNotchiWin {
    param([Parameter(Mandatory = $true)][string]$TargetDir)

    $normalizedTarget = [System.IO.Path]::GetFullPath($TargetDir).TrimEnd('\', '/')
    $exeTarget = Join-Path $normalizedTarget 'notchi-win.exe'
    $procs = @(Get-Process -Name 'notchi-win' -ErrorAction SilentlyContinue)
    foreach ($proc in $procs) {
        $procPath = ''
        try {
            $procPath = $proc.Path
        } catch {
            continue
        }
        if (-not [string]::IsNullOrEmpty($procPath) -and $procPath.Equals($exeTarget, [System.StringComparison]::OrdinalIgnoreCase)) {
            Write-Host "Stopping running notchi-win (PID $($proc.Id))..."
            Stop-Process -Id $proc.Id -ErrorAction SilentlyContinue
            if (-not $proc.WaitForExit(5000)) {
                Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
            }
        }
    }
}

function Copy-FileAtomic {
    param(
        [Parameter(Mandatory = $true)][string]$SourcePath,
        [Parameter(Mandatory = $true)][string]$DestinationPath
    )

    $tmpPath = "$DestinationPath.tmp.$([System.Guid]::NewGuid().ToString('N'))"
    try {
        Copy-Item -LiteralPath $SourcePath -Destination $tmpPath -Force
        Move-Item -LiteralPath $tmpPath -Destination $DestinationPath -Force
    } finally {
        if (Test-Path -LiteralPath $tmpPath) {
            Remove-Item -LiteralPath $tmpPath -Force -ErrorAction SilentlyContinue
        }
    }
}

function Get-StartMenuShortcutPath {
    $programsDir = [Environment]::GetFolderPath('Programs')
    return (Join-Path $programsDir 'NotchiWin.lnk')
}

# Resolve default InstallDir safely
if ([string]::IsNullOrWhiteSpace($InstallDir)) {
    if ([string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
        throw 'LOCALAPPDATA is not set. Specify -InstallDir explicitly.'
    }
    $InstallDir = Join-Path $env:LOCALAPPDATA 'Programs\NotchiWin'
}
$InstallDir = [System.IO.Path]::GetFullPath($InstallDir)
Assert-SafeHookPath -PathValue $InstallDir

$InstalledWinExe = Join-Path $InstallDir 'notchi-win.exe'
$InstalledHookExe = Join-Path $InstallDir 'notchi-hook.exe'
Assert-SafeHookPath -PathValue $InstalledWinExe
Assert-SafeHookPath -PathValue $InstalledHookExe

if ($Uninstall) {
    Write-Host "Uninstalling notchi-win from $InstallDir..."

    if (Test-Path -LiteralPath $InstalledWinExe) {
        try {
            & $InstalledWinExe uninstall-hooks
            if ($LASTEXITCODE -ne 0) {
                Write-Warning "notchi-win uninstall-hooks exited with code $LASTEXITCODE."
            }
        } catch {
            Write-Warning "Failed to invoke uninstall-hooks: $($_.Exception.Message)"
        }
    }

    Stop-InstalledNotchiWin -TargetDir $InstallDir

    if (Test-Path -LiteralPath $RunRegPath) {
        $existingRun = Get-ItemProperty -Path $RunRegPath -Name $RunRegName -ErrorAction SilentlyContinue
        if ($null -ne $existingRun) {
            Remove-ItemProperty -Path $RunRegPath -Name $RunRegName -Force
            Write-Host "[OK] Removed autostart registry entry ($RunRegName)."
        }
    }

    $shortcutPath = Get-StartMenuShortcutPath
    if (Test-Path -LiteralPath $shortcutPath) {
        Remove-Item -LiteralPath $shortcutPath -Force
        Write-Host "[OK] Removed Start Menu shortcut: $shortcutPath"
    }

    foreach ($fileName in $ManagedFiles) {
        $targetFile = Join-Path $InstallDir $fileName
        if (Test-Path -LiteralPath $targetFile) {
            Remove-Item -LiteralPath $targetFile -Force
            Write-Host "[OK] Removed $targetFile"
        }
    }

    if (Test-Path -LiteralPath $InstallDir) {
        $remaining = @(Get-ChildItem -LiteralPath $InstallDir -Force -ErrorAction SilentlyContinue)
        if ($remaining.Count -eq 0) {
            Remove-Item -LiteralPath $InstallDir -Force
            Write-Host "[OK] Removed empty install directory: $InstallDir"
        } else {
            Write-Warning "Install directory is not empty; leaving remaining files untouched: $InstallDir"
        }
    }

    if ($PurgeData -and -not [string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
        $dataDir = Join-Path $env:LOCALAPPDATA 'NotchiWin'
        if (Test-Path -LiteralPath $dataDir) {
            Remove-Item -LiteralPath $dataDir -Recurse -Force
            Write-Host "[OK] Removed user data directory: $dataDir"
        }
    }

    Write-Host 'Uninstall complete.'
    exit 0
}

# --- Install flow ---
$SourceDir = [System.IO.Path]::GetFullPath($SourceDir)
$SourceWinExe = Join-Path $SourceDir 'notchi-win.exe'
$SourceHookExe = Join-Path $SourceDir 'notchi-hook.exe'

if (-not (Test-Path -LiteralPath $SourceWinExe)) {
    throw "Missing notchi-win.exe in $SourceDir"
}
if (-not (Test-Path -LiteralPath $SourceHookExe)) {
    throw "Missing notchi-hook.exe in $SourceDir"
}

# Resolve expected SHA-256 values from explicit params or manifest file
$manifestMap = @{}
if (-not [string]::IsNullOrWhiteSpace($ChecksumFile)) {
    if (-not (Test-Path -LiteralPath $ChecksumFile)) {
        throw "Checksum file not found: $ChecksumFile"
    }
    $manifestMap = Read-ChecksumManifest -ManifestPath $ChecksumFile
} else {
    foreach ($candidate in @('SHA256SUMS.txt', 'SHA256SUMS')) {
        $candidatePath = Join-Path $SourceDir $candidate
        if (Test-Path -LiteralPath $candidatePath) {
            $manifestMap = Read-ChecksumManifest -ManifestPath $candidatePath
            Write-Host "Using checksum manifest: $candidatePath"
            break
        }
    }
}

if ([string]::IsNullOrWhiteSpace($ExpectedWinSha256) -and $manifestMap.ContainsKey('notchi-win.exe')) {
    $ExpectedWinSha256 = $manifestMap['notchi-win.exe']
}
if ([string]::IsNullOrWhiteSpace($ExpectedHookSha256) -and $manifestMap.ContainsKey('notchi-hook.exe')) {
    $ExpectedHookSha256 = $manifestMap['notchi-hook.exe']
}

$hasWinChecksum = -not [string]::IsNullOrWhiteSpace($ExpectedWinSha256)
$hasHookChecksum = -not [string]::IsNullOrWhiteSpace($ExpectedHookSha256)
if ((-not $hasWinChecksum -or -not $hasHookChecksum) -and -not $SkipChecksumVerification) {
    throw 'SHA-256 checksums missing for notchi-win.exe and/or notchi-hook.exe. Supply SHA256SUMS.txt, -ChecksumFile, or -ExpectedWinSha256/-ExpectedHookSha256 (or pass -SkipChecksumVerification for local dev builds).'
}

if ($SkipChecksumVerification) {
    Write-Warning 'Skipping SHA-256 verification (-SkipChecksumVerification specified).'
}

$winHash = Verify-ExpectedHash -FilePath $SourceWinExe -Label 'source notchi-win.exe' -ExpectedHex $ExpectedWinSha256
$hookHash = Verify-ExpectedHash -FilePath $SourceHookExe -Label 'source notchi-hook.exe' -ExpectedHex $ExpectedHookSha256

Stop-InstalledNotchiWin -TargetDir $InstallDir

if (-not (Test-Path -LiteralPath $InstallDir)) {
    New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
}

Copy-FileAtomic -SourcePath $SourceWinExe -DestinationPath $InstalledWinExe
Copy-FileAtomic -SourcePath $SourceHookExe -DestinationPath $InstalledHookExe

# Re-verify installed binaries match the verified source hashes
Verify-ExpectedHash -FilePath $InstalledWinExe -Label 'installed notchi-win.exe' -ExpectedHex $winHash | Out-Null
Verify-ExpectedHash -FilePath $InstalledHookExe -Label 'installed notchi-hook.exe' -ExpectedHex $hookHash | Out-Null

# Ship GPL-3.0-only LICENSE and THIRD_PARTY_NOTICES.md beside the executables when present
foreach ($docName in @('LICENSE', 'THIRD_PARTY_NOTICES.md')) {
    $docSrc = Join-Path $SourceDir $docName
    if (Test-Path -LiteralPath $docSrc) {
        Copy-FileAtomic -SourcePath $docSrc -DestinationPath (Join-Path $InstallDir $docName)
    }
}

if (-not $SkipHooks) {
    $hookArgs = @('install-hooks', '--hook-exe', $InstalledHookExe, '--opencode-version', $OpenCodeVersion)
    Write-Host "Running: $InstalledWinExe $($hookArgs -join ' ')"
    & $InstalledWinExe @hookArgs
    if ($LASTEXITCODE -ne 0) {
        throw "notchi-win.exe install-hooks failed with exit code $LASTEXITCODE"
    }
} else {
    Write-Host 'Skipping hook/plugin installation (-SkipHooks specified).'
}

if ($CreateStartMenuShortcut) {
    $shortcutPath = Get-StartMenuShortcutPath
    $shell = New-Object -ComObject WScript.Shell
    $shortcut = $shell.CreateShortcut($shortcutPath)
    $shortcut.TargetPath = $InstalledWinExe
    $shortcut.WorkingDirectory = $InstallDir
    $shortcut.Description = 'NotchiWin - Coding-Agent Companion & Synchronized YouTube Lyrics'
    $shortcut.Save()
    [System.Runtime.InteropServices.Marshal]::ReleaseComObject($shortcut) | Out-Null
    [System.Runtime.InteropServices.Marshal]::ReleaseComObject($shell) | Out-Null
    Write-Host "[OK] Created Start Menu shortcut: $shortcutPath"
}

if ($EnableAutostart) {
    if (-not (Test-Path -LiteralPath $RunRegPath)) {
        New-Item -Path $RunRegPath -Force | Out-Null
    }
    Set-ItemProperty -Path $RunRegPath -Name $RunRegName -Value "`"$InstalledWinExe`"" -Type String
    Write-Host "[OK] Enabled HKCU Run autostart ($RunRegName)."
}

Write-Host ''
Write-Host "notchi-win installed successfully to: $InstallDir"
Write-Host "  - $InstalledWinExe"
Write-Host "  - $InstalledHookExe"
Write-Host 'Tip: Run `notchi-win.exe doctor` to verify Antigravity & OpenCode integration health.'
