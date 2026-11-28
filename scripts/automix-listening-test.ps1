# ==============================================================================
# YTM-RS Extended - Intelligent AutoMix Developer Listening Test Launcher
# Phase 6.2: Real-World Musical Intelligence Accuracy & Transition Re-Evaluation
# ==============================================================================

[CmdletBinding()]
param(
    [switch]$BuildRelease
)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
$BinaryPath = Join-Path $RepoRoot "target\release\ytm-rs.exe"
$TestDataDir = Join-Path $RepoRoot "target\test-data-dir"
$LogDir = Join-Path $RepoRoot "logs\listening-tests"

# Ensure directories exist
if (!(Test-Path $TestDataDir)) {
    New-Item -ItemType Directory -Path $TestDataDir -Force | Out-Null
}
if (!(Test-Path $LogDir)) {
    New-Item -ItemType Directory -Path $LogDir -Force | Out-Null
}

# Preserve user login session safely:
# If user already logged in via production or previous run, copy app.ron into isolated test dir
$ProdDir = Join-Path $env:APPDATA "ytm-rs"
$ProdAppRon = Join-Path $ProdDir "app.ron"
$TestAppRon = Join-Path $TestDataDir "app.ron"
if (!(Test-Path $TestAppRon) -and (Test-Path $ProdAppRon)) {
    Write-Host "[INFO] Preserving existing test login session (copying app.ron)..." -ForegroundColor Cyan
    Copy-Item -Path $ProdAppRon -Destination $TestAppRon -Force
}

function Check-Binary {
    if (!(Test-Path $BinaryPath)) {
        Write-Host "`n[ERROR] Release binary not found at: $BinaryPath" -ForegroundColor Red
        Write-Host "Please build the release binary first using:" -ForegroundColor Yellow
        Write-Host "  cargo build --release --locked" -ForegroundColor White
        Write-Host "or run this script with -BuildRelease switch.`n" -ForegroundColor Yellow
        return $false
    }
    return $true
}

if ($BuildRelease) {
    Write-Host "[BUILD] Compiling release executable..." -ForegroundColor Cyan
    $tc = "$env:USERPROFILE\.rustup\toolchains\stable-x86_64-pc-windows-msvc\bin"
    $env:PATH = "$tc;$env:PATH"
    $env:CARGO_PROFILE_RELEASE_LTO = "off"
    $env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "16"
    & cargo build --release --locked
    if ($LASTEXITCODE -ne 0) {
        Write-Host "[ERROR] Build failed." -ForegroundColor Red
        exit 1
    }
}

function Launch-Ytm {
    param(
        [string]$ModeName,
        [hashtable]$EnvVars
    )

    if (!(Check-Binary)) {
        Pause
        return
    }

    $Timestamp = Get-Date -Format "yyyy-MM-dd_HH-mm-ss"
    $LogFile = Join-Path $LogDir "automix_${ModeName}_${Timestamp}.log"

    Write-Host "`n========================================================" -ForegroundColor Green
    Write-Host " Launching YTM-RS Extended: Mode $ModeName" -ForegroundColor Green
    Write-Host " Log file: $LogFile" -ForegroundColor Yellow
    Write-Host " Data dir: $TestDataDir" -ForegroundColor Yellow
    Write-Host " Configuration:" -ForegroundColor DarkCyan
    foreach ($k in $EnvVars.Keys) {
        Write-Host "   $k = $($EnvVars[$k])" -ForegroundColor DarkGray
    }
    Write-Host " Transition Telemetry to Monitor:" -ForegroundColor DarkCyan
    Write-Host "   [SECONDARY_DECK_STAGED] -> Secondary track decoded into ring buffer" -ForegroundColor DarkGray
    Write-Host "   [SECONDARY_PCM_READY]   -> Deck B ring buffer primed with audio" -ForegroundColor DarkGray
    Write-Host "   [TRANSITION_ARMED]      -> Transition plan & schedule confirmed" -ForegroundColor DarkGray
    Write-Host "   [TRANSITION_STARTED]    -> Overlap blend actively playing" -ForegroundColor DarkGray
    Write-Host "   [QUEUE_COMMITTED]       -> Playback ownership transferred to next track" -ForegroundColor DarkGray
    Write-Host "   [TRANSITION_COMPLETED]  -> Transition finished smoothly" -ForegroundColor DarkGray
    Write-Host "========================================================`n" -ForegroundColor Green

    # Save previous environment
    $OldEnv = @{}
    foreach ($k in $EnvVars.Keys) {
        $OldEnv[$k] = [System.Environment]::GetEnvironmentVariable($k)
        [System.Environment]::SetEnvironmentVariable($k, $EnvVars[$k])
    }
    $OldEnv["YTM_DATA_DIR"] = [System.Environment]::GetEnvironmentVariable("YTM_DATA_DIR")
    $OldEnv["YTM_LOG"] = [System.Environment]::GetEnvironmentVariable("YTM_LOG")
    $OldEnv["RUST_LOG"] = [System.Environment]::GetEnvironmentVariable("RUST_LOG")

    [System.Environment]::SetEnvironmentVariable("YTM_DATA_DIR", $TestDataDir)
    [System.Environment]::SetEnvironmentVariable("YTM_LOG", $LogFile)
    [System.Environment]::SetEnvironmentVariable("RUST_LOG", "warn,ytm_rs=info")

    try {
        & $BinaryPath
    } finally {
        # Restore environment
        foreach ($k in $OldEnv.Keys) {
            [System.Environment]::SetEnvironmentVariable($k, $OldEnv[$k])
        }
        Write-Host "`n[INFO] YTM-RS session ended. Environment variables restored." -ForegroundColor Cyan
        Write-Host "[INFO] Session log written to: $LogFile`n" -ForegroundColor Cyan
    }
}

function Show-Menu {
    Clear-Host
    Write-Host "===================================================================" -ForegroundColor Cyan
    Write-Host "  YTM-RS Extended - Phase 6.2 Real-World Listening Validation Menu" -ForegroundColor Cyan
    Write-Host "===================================================================" -ForegroundColor Cyan
    Write-Host " 1. Original Playback (Mode A)        - Upstream gapless, AutoMix disabled"
    Write-Host " 2. Fixed Crossfade (Mode B)          - Conventional 5-second fixed crossfade"
    Write-Host " 3. Intelligent AutoMix (Mode C)      - Phase 6.2 musical analysis & adaptive planner"
    Write-Host " 4. Open Listening-Test Logs Folder   - View transition logs & diagnostic reports"
    Write-Host " 5. Exit"
    Write-Host "===================================================================" -ForegroundColor Cyan
    Write-Host ""
}

# Interactive Menu Loop
while ($true) {
    Show-Menu
    $choice = Read-Host "Select option [1-5]"
    switch ($choice) {
        "1" {
            Launch-Ytm -ModeName "ModeA_Original" -EnvVars @{
                "YTM_AUTOMIX_DEV" = "0"
                "YTM_AUTOMIX_MODE" = ""
                "YTM_AUTOMIX_DIAG" = "0"
            }
            Write-Host "Press any key to return to menu..." -ForegroundColor DarkGray
            $null = $Host.UI.RawUI.ReadKey("NoEcho,IncludeKeyDown")
        }
        "2" {
            Launch-Ytm -ModeName "ModeB_FixedCrossfade" -EnvVars @{
                "YTM_AUTOMIX_DEV" = "1"
                "YTM_AUTOMIX_MODE" = "fixed"
                "YTM_AUTOMIX_OVERLAP_MS" = "5000"
                "YTM_AUTOMIX_DIAG" = "1"
            }
            Write-Host "Press any key to return to menu..." -ForegroundColor DarkGray
            $null = $Host.UI.RawUI.ReadKey("NoEcho,IncludeKeyDown")
        }
        "3" {
            Launch-Ytm -ModeName "ModeC_IntelligentAutoMix" -EnvVars @{
                "YTM_AUTOMIX_DEV" = "1"
                "YTM_AUTOMIX_MODE" = "intelligent"
                "YTM_AUTOMIX_DIAG" = "1"
            }
            Write-Host "Press any key to return to menu..." -ForegroundColor DarkGray
            $null = $Host.UI.RawUI.ReadKey("NoEcho,IncludeKeyDown")
        }
        "4" {
            Write-Host "[INFO] Opening logs directory: $LogDir" -ForegroundColor Cyan
            Start-Process explorer.exe $LogDir
        }
        "5" {
            Write-Host "Exiting launcher. Goodbye!" -ForegroundColor Green
            exit 0
        }
        default {
            Write-Host "Invalid option. Please choose 1, 2, 3, 4, or 5." -ForegroundColor Red
            Start-Sleep -Seconds 1
        }
    }
}
