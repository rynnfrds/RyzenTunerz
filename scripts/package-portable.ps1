<#
.SYNOPSIS
    Builds release binaries and packages a one-folder portable RyzenTunerz distribution.
#>
[CmdletBinding()]
param(
    [string]$OutputDir = "",
    [switch]$SkipBuild,
    [switch]$CleanLibs
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($OutputDir)) {
    $OutputDir = Join-Path $RepoRoot "dist\RyzenTunerz-portable"
}

Push-Location $RepoRoot
try {
    if (-not $SkipBuild) {
        Write-Host "Building release workspace..."
        $prevPref = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        & cargo build --release --workspace --locked
        $exitCode = $LASTEXITCODE
        $ErrorActionPreference = $prevPref
        if ($exitCode -ne 0) {
            throw "cargo build --release --workspace failed with exit code $exitCode"
        }
    }

    $ReleaseDir = Join-Path $RepoRoot "target\release"
    $CoreExe = Join-Path $ReleaseDir "ryzentunerz.exe"
    $UiExe = Join-Path $ReleaseDir "ryzentunerz-ui.exe"

    if (-not (Test-Path $CoreExe)) { throw "Missing release binary: $CoreExe" }
    if (-not (Test-Path $UiExe)) { throw "Missing release binary: $UiExe" }

    $LibsDir = Join-Path $OutputDir "libs"
    New-Item -ItemType Directory -Path $OutputDir -Force | Out-Null
    if ($CleanLibs -and (Test-Path $LibsDir)) {
        Remove-Item -Path $LibsDir -Recurse -Force
    }
    New-Item -ItemType Directory -Path $LibsDir -Force | Out-Null

    Copy-Item -Path $CoreExe -Destination (Join-Path $OutputDir "ryzentunerz.exe") -Force
    Copy-Item -Path $UiExe -Destination (Join-Path $OutputDir "ryzentunerz-ui.exe") -Force

    $LauncherPath = Join-Path $OutputDir "Start RyzenTunerz.cmd"
    @(
        "@echo off",
        'start "" /D "%~dp0" "%~dp0ryzentunerz-ui.exe" --start-core'
    ) | Set-Content -LiteralPath $LauncherPath -Encoding Ascii

    # The previous package shortcut started only the background core and could
    # not follow the portable folder when it was moved.
    $LegacyShortcut = Join-Path $OutputDir "RyzenTunerz.lnk"
    if (Test-Path -LiteralPath $LegacyShortcut) {
        Remove-Item -LiteralPath $LegacyShortcut -Force
    }

    foreach ($doc in @("README.md", "LICENSE", "config.example.toml")) {
        $src = Join-Path $RepoRoot $doc
        if (Test-Path $src) {
            Copy-Item -Path $src -Destination (Join-Path $OutputDir $doc) -Force
        }
    }

    $DocsSrc = Join-Path $RepoRoot "docs"
    $DocsDest = Join-Path $OutputDir "docs"
    if (Test-Path $DocsDest) {
        Remove-Item -Path $DocsDest -Recurse -Force
    }
    if (Test-Path $DocsSrc) {
        Copy-Item -Path $DocsSrc -Destination $DocsDest -Recurse -Force
    }

    Write-Host ""
    Write-Host "Portable package created at: $OutputDir"
    Get-ChildItem -Path $OutputDir -File | Select-Object Name, @{Name="SizeKB";Expression={[math]::Round($_.Length / 1KB, 1)}} | Format-Table -AutoSize
    Write-Host "Launch the app with 'Start RyzenTunerz.cmd'. Keep this folder together when moving it."
    Write-Host "Note: Place compatible libryzenadj.dll (LGPL-3.0) inside '$LibsDir' (or a subfolder under 'libs\') or next to ryzentunerz.exe for SMU tuning."
}
finally {
    Pop-Location
}
