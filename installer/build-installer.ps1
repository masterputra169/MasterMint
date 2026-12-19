# Builds dist\MasterMint-Setup.exe (100% pure-Rust self-contained Windows Installer)
# Prerequisites: cargo build --release --bin mastermint-app --bin mastermint
$ErrorActionPreference = "Stop"

$RootDir    = Split-Path -Parent $PSScriptRoot
$ReleaseDir = Join-Path $RootDir "target\release"
$DistDir    = Join-Path $RootDir "dist"

New-Item -ItemType Directory -Force -Path $DistDir | Out-Null

$DesktopSrc = Join-Path $ReleaseDir "mastermint-app.exe"
$CliSrc     = Join-Path $ReleaseDir "mastermint.exe"

if (-not (Test-Path $DesktopSrc)) { throw "Missing $DesktopSrc — run cargo build --release first." }
if (-not (Test-Path $CliSrc))     { throw "Missing $CliSrc — run cargo build --release first." }

# 1. Copy standalone portable executables to dist\
Copy-Item -Force $DesktopSrc (Join-Path $DistDir "mastermint-app.exe")
Copy-Item -Force $CliSrc     (Join-Path $DistDir "mastermint.exe")

# 2. Compile self-contained Rust installer embedding both release EXEs + uninstaller
$SetupSrc = Join-Path $PSScriptRoot "setup.rs"
$SetupExe = Join-Path $DistDir "MasterMint-Setup.exe"

Write-Host "Compiling 100% pure-Rust installer -> $SetupExe ..." -ForegroundColor Cyan
& rustc --edition 2024 -O $SetupSrc -o $SetupExe
if ($LASTEXITCODE -ne 0) {
    throw "rustc failed to compile $SetupSrc (exit code $LASTEXITCODE)"
}

Write-Host "Successfully built:" -ForegroundColor Green
Get-ChildItem $DistDir | Select-Object Name, @{N='SizeMB';E={[math]::Round($_.Length/1MB, 2)}}, LastWriteTime | Format-Table -AutoSize
