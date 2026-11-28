# ==============================================================================
# YTM-RS Extended - Intelligent AutoMix Live Resource Monitor
# Phase 6.1: Live Resource Profiling & Real-Time Safety Audit
# ==============================================================================

[CmdletBinding()]
param(
    [int]$IntervalSeconds = 2,
    [string]$CsvOutput = ""
)

$ErrorActionPreference = "Continue"
$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
$LogDir = Join-Path $RepoRoot "logs\listening-tests"

$LogicalCores = [System.Environment]::ProcessorCount
Write-Host "===================================================================" -ForegroundColor Cyan
Write-Host "  YTM-RS Extended - Live Resource Monitor ($LogicalCores Logical Cores)" -ForegroundColor Cyan
Write-Host "===================================================================" -ForegroundColor Cyan
Write-Host "Waiting for 'ytm-rs.exe' process..." -ForegroundColor Yellow

$csvRecords = @()

try {
    while ($true) {
        $proc = Get-Process -Name "ytm-rs" -ErrorAction SilentlyContinue | Select-Object -First 1

        if ($null -eq $proc) {
            Write-Host "`r[WAITING] 'ytm-rs.exe' is not running. Retrying in ${IntervalSeconds}s..." -NoNewline -ForegroundColor DarkGray
            Start-Sleep -Seconds $IntervalSeconds
            continue
        }

        # Sample CPU over interval
        $cpuStart = $proc.TotalProcessorTime.TotalMilliseconds
        $timeStart = [System.Diagnostics.Stopwatch]::GetTimestamp()
        Start-Sleep -Seconds $IntervalSeconds

        $proc.Refresh()
        $cpuEnd = $proc.TotalProcessorTime.TotalMilliseconds
        $timeEnd = [System.Diagnostics.Stopwatch]::GetTimestamp()

        $elapsedSeconds = ($timeEnd - $timeStart) / [System.Diagnostics.Stopwatch]::Frequency
        $cpuUsedMs = $cpuEnd - $cpuStart
        $overallCpuPercent = ($cpuUsedMs / ($elapsedSeconds * 1000.0 * $LogicalCores)) * 100.0
        $singleCoreEquivPercent = ($cpuUsedMs / ($elapsedSeconds * 1000.0)) * 100.0

        $workingSetMb = [Math]::Round($proc.WorkingSet64 / 1MB, 2)
        $privateMb = [Math]::Round($proc.PrivateMemorySize64 / 1MB, 2)
        $threadCount = $proc.Threads.Count

        # Check latest log for recent underrun / transition diagnostics
        $latestLog = Get-ChildItem -Path $LogDir -Filter "*.log" -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -First 1
        $underruns = 0
        $lastState = "Unknown"
        if ($null -ne $latestLog) {
            $recentLines = Get-Content -Path $latestLog.FullName -Tail 20 -ErrorAction SilentlyContinue
            foreach ($line in $recentLines) {
                if ($line -match "ur=(\d+)") {
                    $underruns = [int]$matches[1]
                }
                if ($line -match "state=(\w+)") {
                    $lastState = $matches[1]
                }
            }
        }

        $timestamp = Get-Date -Format "HH:mm:ss"

        # Console Output
        $outputLine = "[{0}] PID: {1,5} | CPU: {2,5:F1}% (Single-Core: {3,5:F1}%) | RAM (WS): {4,6:F1} MB | Private: {5,6:F1} MB | Threads: {6,2} | State: {7,-12} | Underruns: {8}" -f `
            $timestamp, $proc.Id, $overallCpuPercent, $singleCoreEquivPercent, $workingSetMb, $privateMb, $threadCount, $lastState, $underruns

        if ($overallCpuPercent -gt 15.0 -or $underruns -gt 0) {
            Write-Host $outputLine -ForegroundColor Yellow
        } else {
            Write-Host $outputLine -ForegroundColor Green
        }

        if ($CsvOutput -ne "") {
            $record = [PSCustomObject]@{
                Timestamp = $timestamp
                ProcessId = $proc.Id
                TotalCpuPercent = [Math]::Round($overallCpuPercent, 2)
                SingleCoreEquivPercent = [Math]::Round($singleCoreEquivPercent, 2)
                WorkingSetMB = $workingSetMb
                PrivateMemoryMB = $privateMb
                ThreadCount = $threadCount
                EngineState = $lastState
                UnderrunCount = $underruns
            }
            $csvRecords += $record
            $record | Export-Csv -Path $CsvOutput -Append -NoTypeInformation
        }
    }
} finally {
    Write-Host "`n[INFO] Monitor stopped." -ForegroundColor Cyan
    if ($CsvOutput -ne "" -and (Test-Path $CsvOutput)) {
        Write-Host "[INFO] CSV metrics saved to: $CsvOutput" -ForegroundColor Cyan
    }
}
