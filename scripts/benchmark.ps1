<#
.SYNOPSIS
    Measures RyzenTunerz release binary startup time, idle CPU, private/working set RAM,
    and GUI open/close memory reclamation strictly using --mock mode (no hardware writes).
#>
[CmdletBinding()]
param(
    [int]$IdleSeconds = 15,
    [string]$OutJson = ""
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$ReleaseDir = Join-Path $RepoRoot "target\release"
$CoreExe = Join-Path $ReleaseDir "ryzentunerz.exe"
$UiExe = Join-Path $ReleaseDir "ryzentunerz-ui.exe"

if (-not (Test-Path $CoreExe)) { throw "Missing $CoreExe. Run 'cargo build --release --workspace' first." }
if (-not (Test-Path $UiExe)) { throw "Missing $UiExe. Run 'cargo build --release --workspace' first." }

function Get-PrivateWorkingSetBytes {
    param([int]$ProcessId)
    try {
        $proc = Get-Process -Id $ProcessId -ErrorAction Stop
        $instanceName = $proc.ProcessName
        # Match exact PID via ID Process counter so multiple instances or exact match are accurate
        $counters = (Get-Counter "\Process(*)\ID Process" -ErrorAction SilentlyContinue).CounterSamples |
            Where-Object { [int]$_.CookedValue -eq $ProcessId }
        foreach ($sample in $counters) {
            $inst = $sample.InstanceName
            $privPath = "\Process($inst)\Working Set - Private"
            $val = (Get-Counter $privPath -ErrorAction SilentlyContinue).CounterSamples | Select-Object -First 1 -ExpandProperty CookedValue
            if ($null -ne $val) { return [double]$val }
        }
    } catch { }
    return $null
}

$TempCfg = Join-Path $env:TEMP "ryzentunerz-bench-$([guid]::NewGuid().ToString('N')).toml"
$LogicalCpus = [Environment]::ProcessorCount
$CoreProc = $null
$UiProc = $null

try {
    # 1. Measure startup time to Named Pipe IPC readiness
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $CoreProc = Start-Process -FilePath $CoreExe -ArgumentList @("--mock", "--config", $TempCfg) -PassThru
    $pipeReady = $false
    while ($sw.ElapsedMilliseconds -lt 10000) {
        if (Test-Path "\\.\pipe\RyzenTunerzIpcMock") {
            $pipeReady = $true
            break
        }
        if ($CoreProc.HasExited) {
            throw "ryzentunerz.exe exited unexpectedly with code $($CoreProc.ExitCode)"
        }
        Start-Sleep -Milliseconds 10
    }
    $sw.Stop()
    $startupMs = $sw.ElapsedMilliseconds

    # Allow 1.5s settle before sampling idle steady-state
    Start-Sleep -Milliseconds 1500
    $CoreProc.Refresh()
    $cpuStart = $CoreProc.TotalProcessorTime.TotalSeconds
    $wallStart = Get-Date

    $privateSamples = @()
    $workingSetSamples = @()
    $commitSamples = @()

    for ($i = 0; $i -lt $IdleSeconds; $i++) {
        Start-Sleep -Seconds 1
        $CoreProc.Refresh()
        if ($CoreProc.HasExited) {
            throw "ryzentunerz.exe exited during idle sampling."
        }
        $pws = Get-PrivateWorkingSetBytes -ProcessId $CoreProc.Id
        if ($null -ne $pws) { $privateSamples += ($pws / 1MB) }
        $workingSetSamples += ($CoreProc.WorkingSet64 / 1MB)
        $commitSamples += ($CoreProc.PrivateMemorySize64 / 1MB)
    }

    $CoreProc.Refresh()
    $cpuEnd = $CoreProc.TotalProcessorTime.TotalSeconds
    $wallElapsed = ((Get-Date) - $wallStart).TotalSeconds
    $idleCpuPct = (($cpuEnd - $cpuStart) / ($wallElapsed * $LogicalCpus)) * 100.0

    # 2. Measure GUI open & close lifecycle against isolated mock pipe
    $UiProc = Start-Process -FilePath $UiExe -ArgumentList @("--pipe", "\\.\pipe\RyzenTunerzIpcMock") -PassThru
    Start-Sleep -Milliseconds 2500
    $UiProc.Refresh()
    $CoreProc.Refresh()

    $uiOpenWsMb = if (-not $UiProc.HasExited) { [math]::Round($UiProc.WorkingSet64 / 1MB, 2) } else { $null }
    $uiOpenPrivWs = if (-not $UiProc.HasExited) {
        $v = Get-PrivateWorkingSetBytes -ProcessId $UiProc.Id
        if ($null -ne $v) { [math]::Round($v / 1MB, 2) } else { $null }
    } else { $null }
    $coreDuringUiWsMb = [math]::Round($CoreProc.WorkingSet64 / 1MB, 2)

    if (-not $UiProc.HasExited) {
        $null = $UiProc.CloseMainWindow()
        if (-not $UiProc.WaitForExit(3000)) {
            $UiProc.Kill()
            $UiProc.WaitForExit(2000)
        }
    }
    Start-Sleep -Milliseconds 1000
    $CoreProc.Refresh()
    $coreAfterUiCloseWsMb = [math]::Round($CoreProc.WorkingSet64 / 1MB, 2)
    $coreAfterUiClosePrivWs = Get-PrivateWorkingSetBytes -ProcessId $CoreProc.Id
    $coreAfterUiClosePrivMb = if ($null -ne $coreAfterUiClosePrivWs) { [math]::Round($coreAfterUiClosePrivWs / 1MB, 2) } else { $null }

    # 3. Binary & UXTU comparison (read-only disk inspection only)
    $coreSizeMb = [math]::Round((Get-Item $CoreExe).Length / 1MB, 2)
    $uiSizeMb = [math]::Round((Get-Item $UiExe).Length / 1MB, 2)
    $uxtuDir = "C:\Program Files\JamesCJ60\Universal x86 Tuning Utility"
    $uxtuDiskMb = $null
    if (Test-Path $uxtuDir) {
        $uxtuBytes = (Get-ChildItem -Path $uxtuDir -Recurse -File -ErrorAction SilentlyContinue | Measure-Object -Property Length -Sum).Sum
        $uxtuDiskMb = [math]::Round($uxtuBytes / 1MB, 2)
    }

    $avgPrivWs = if ($privateSamples.Count -gt 0) { [math]::Round(($privateSamples | Measure-Object -Average).Average, 2) } else { $null }
    $avgWs = [math]::Round(($workingSetSamples | Measure-Object -Average).Average, 2)
    $avgCommit = [math]::Round(($commitSamples | Measure-Object -Average).Average, 2)

    $result = [ordered]@{
        timestamp = (Get-Date).ToString("o")
        mode = "mock"
        pipe_ready = $pipeReady
        startup_to_ipc_ms = $startupMs
        idle_duration_s = $IdleSeconds
        idle_cpu_percent = [math]::Round($idleCpuPct, 3)
        core_idle_private_working_set_mb = $avgPrivWs
        core_idle_working_set_mb = $avgWs
        core_idle_private_commit_mb = $avgCommit
        ui_open_working_set_mb = $uiOpenWsMb
        ui_open_private_working_set_mb = $uiOpenPrivWs
        core_during_ui_working_set_mb = $coreDuringUiWsMb
        core_after_ui_close_working_set_mb = $coreAfterUiCloseWsMb
        core_after_ui_close_private_working_set_mb = $coreAfterUiClosePrivMb
        binary_core_mb = $coreSizeMb
        binary_ui_mb = $uiSizeMb
        binary_total_mb = [math]::Round($coreSizeMb + $uiSizeMb, 2)
        uxtu_install_disk_mb = $uxtuDiskMb
    }

    $json = $result | ConvertTo-Json -Depth 4
    Write-Output $json
    if (-not [string]::IsNullOrWhiteSpace($OutJson)) {
        $json | Set-Content -Path $OutJson -Encoding UTF8
    }
}
finally {
    if ($UiProc -and -not $UiProc.HasExited) {
        Stop-Process -Id $UiProc.Id -Force -ErrorAction SilentlyContinue
    }
    if ($CoreProc -and -not $CoreProc.HasExited) {
        Stop-Process -Id $CoreProc.Id -Force -ErrorAction SilentlyContinue
    }
    if (Test-Path $TempCfg) {
        Remove-Item -Path $TempCfg -Force -ErrorAction SilentlyContinue
    }
}
