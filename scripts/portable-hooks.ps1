#Requires -Version 5.1
<#
.SYNOPSIS
    Connect or disconnect Antigravity & OpenCode hooks directly for a portable notchi-win folder.

.DESCRIPTION
    Unlike install-windows.ps1, this script does NOT copy binaries into
    %LOCALAPPDATA%\Programs\NotchiWin. It configures Antigravity hooks.json and
    OpenCode plugins/notchi-win.js to talk directly to this portable folder's
    notchi-hook.exe and data\ipc.json (or notchi-win-data\ipc.json).

.EXAMPLE
    .\portable-hooks.ps1
    .\portable-hooks.ps1 -OpenCodeVersion v2
    .\portable-hooks.ps1 -Disable
#>
[CmdletBinding()]
param(
    [ValidateSet('auto', 'v1', 'v2')]
    [string]$OpenCodeVersion = 'auto',

    [switch]$Disable,

    [switch]$Force
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$PortableDir = $PSScriptRoot
$WinExe = Join-Path $PortableDir 'notchi-win.exe'
if (-not (Test-Path -LiteralPath $WinExe)) {
    throw "Missing notchi-win.exe in $PortableDir"
}

if ($Disable) {
    $argsList = @('uninstall-hooks', '--portable')
    if ($Force) { $argsList += '--force' }
    Write-Host "Running: $WinExe $($argsList -join ' ')"
    & $WinExe @argsList
    if ($LASTEXITCODE -ne 0) {
        throw "uninstall-hooks --portable failed with exit code $LASTEXITCODE"
    }
    Write-Host '[OK] Portable hooks removed (other user hooks preserved).'
    exit 0
}

$argsList = @('install-hooks', '--portable', '--opencode-version', $OpenCodeVersion)
if ($Force) { $argsList += '--force' }
Write-Host "Running: $WinExe $($argsList -join ' ')"
& $WinExe @argsList
if ($LASTEXITCODE -ne 0) {
    throw "install-hooks --portable failed with exit code $LASTEXITCODE"
}
Write-Host '[OK] Portable hooks registered against this folder.'
Write-Host 'Tip: Run `.\notchi-win.exe doctor --portable` to inspect integration health.'
