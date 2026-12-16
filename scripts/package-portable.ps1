<#
.SYNOPSIS
    Builds release binaries and packages a portable RyzenTunerz distribution.
#>
[CmdletBinding()]
param(
    [string]$OutputDir = "",
    [switch]$SkipBuild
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
        $proc = Start-Process -FilePath "cargo" -ArgumentList @("build", "--release", "--workspace") -NoNewWindow -PassThru -Wait
        if ($proc.ExitCode -ne 0) {
            throw "cargo build --release --workspace failed with exit code $($proc.ExitCode)"
        }
    }

    $ReleaseDir = Join-Path $RepoRoot "target\release"
    $CoreExe = Join-Path $ReleaseDir "ryzentunerz.exe"
    $UiExe = Join-Path $ReleaseDir "ryzentunerz-ui.exe"

    if (-not (Test-Path $CoreExe)) { throw "Missing release binary: $CoreExe" }
    if (-not (Test-Path $UiExe)) { throw "Missing release binary: $UiExe" }

    if (Test-Path $OutputDir) {
        Remove-Item -Path $OutputDir -Recurse -Force
    }
    New-Item -ItemType Directory -Path $OutputDir -Force | Out-Null
    New-Item -ItemType Directory -Path (Join-Path $OutputDir "libs") -Force | Out-Null

    Copy-Item -Path $CoreExe -Destination (Join-Path $OutputDir "ryzentunerz.exe") -Force
    Copy-Item -Path $UiExe -Destination (Join-Path $OutputDir "ryzentunerz-ui.exe") -Force

    foreach ($doc in @("README.md", "LICENSE", "config.example.toml")) {
        $src = Join-Path $RepoRoot $doc
        if (Test-Path $src) {
            Copy-Item -Path $src -Destination (Join-Path $OutputDir $doc) -Force
        }
    }

    $DocsSrc = Join-Path $RepoRoot "docs"
    if (Test-Path $DocsSrc) {
        Copy-Item -Path $DocsSrc -Destination (Join-Path $OutputDir "docs") -Recurse -Force
    }

    Write-Host ""
    Write-Host "Portable package created at: $OutputDir"
    Get-ChildItem -Path $OutputDir -File | Select-Object Name, @{Name="SizeKB";Expression={[math]::Round($_.Length / 1KB, 1)}} | Format-Table -AutoSize
    Write-Host "Note: Place compatible libryzenadj.dll (LGPL-3.0) inside '$OutputDir\libs\' or next to ryzentunerz.exe for SMU tuning."
}
finally {
    Pop-Location
}
