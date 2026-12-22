# MasterMint Windows Installer Script
# Installs MasterMint Desktop (mastermint-app.exe) and CLI/MCP (mastermint.exe)
# into %LOCALAPPDATA%\Programs\MasterMint, adds Desktop & Start Menu shortcuts,
# adds MasterMint to User PATH, and registers Add/Remove Programs uninstaller.

$ErrorActionPreference = "Stop"

$AppName      = "MasterMint"
$AppVersion   = "0.2.5"
$Publisher    = "MasterMint"
$InstallDir   = Join-Path $env:LOCALAPPDATA "Programs\MasterMint"
$SourceDir    = $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($SourceDir)) {
    $SourceDir = (Get-Location).Path
}

Write-Host "==========================================" -ForegroundColor Cyan
Write-Host "  Installing $AppName v$AppVersion" -ForegroundColor Cyan
Write-Host "==========================================" -ForegroundColor Cyan

# 1. Create target directory
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null

# 2. Best-effort stop running instances before overwriting binaries
foreach ($proc in @("mastermint-app", "mastermint")) {
    Get-Process -Name $proc -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
}

# 3. Copy binaries and uninstaller
$FilesToCopy = @("mastermint-app.exe", "mastermint.exe", "uninstall.ps1")
foreach ($file in $FilesToCopy) {
    $src = Join-Path $SourceDir $file
    if (-not (Test-Path $src)) {
        throw "Required file missing from installer package: $src"
    }
    Copy-Item -Force -Path $src -Destination (Join-Path $InstallDir $file)
}

$DesktopExe   = Join-Path $InstallDir "mastermint-app.exe"
$UninstallPs1 = Join-Path $InstallDir "uninstall.ps1"

# 3. Create Start Menu and Desktop shortcuts
$WshShell = New-Object -ComObject WScript.Shell

$StartMenuDir = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\MasterMint"
New-Item -ItemType Directory -Force -Path $StartMenuDir | Out-Null

$StartShortcut = $WshShell.CreateShortcut((Join-Path $StartMenuDir "MasterMint.lnk"))
$StartShortcut.TargetPath = $DesktopExe
$StartShortcut.WorkingDirectory = $InstallDir
$StartShortcut.Description = "MasterMint — Native Rust EVM NFT Minting Suite"
$StartShortcut.Save()

$UninstallShortcut = $WshShell.CreateShortcut((Join-Path $StartMenuDir "Uninstall MasterMint.lnk"))
$UninstallShortcut.TargetPath = "powershell.exe"
$UninstallShortcut.Arguments = "-NoProfile -ExecutionPolicy Bypass -File `"$UninstallPs1`""
$UninstallShortcut.WorkingDirectory = $InstallDir
$UninstallShortcut.Description = "Uninstall MasterMint"
$UninstallShortcut.Save()

$DesktopDir = [Environment]::GetFolderPath("Desktop")
if (-not [string]::IsNullOrWhiteSpace($DesktopDir) -and (Test-Path $DesktopDir)) {
    $DesktopShortcut = $WshShell.CreateShortcut((Join-Path $DesktopDir "MasterMint.lnk"))
    $DesktopShortcut.TargetPath = $DesktopExe
    $DesktopShortcut.WorkingDirectory = $InstallDir
    $DesktopShortcut.Description = "MasterMint — Native Rust EVM NFT Minting Suite"
    $DesktopShortcut.Save()
}

# 4. Add InstallDir to User PATH if not already present
$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
$PathEntries = @()
if (-not [string]::IsNullOrWhiteSpace($UserPath)) {
    $PathEntries = $UserPath -split ";" | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
}
if ($PathEntries -notcontains $InstallDir) {
    $NewPath = (($PathEntries + $InstallDir) -join ";")
    [Environment]::SetEnvironmentVariable("Path", $NewPath, "User")
}

# 5. Register Add/Remove Programs (HKCU — no admin required)
$UninstallRegPath = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\MasterMint"
New-Item -Path $UninstallRegPath -Force | Out-Null
Set-ItemProperty -Path $UninstallRegPath -Name "DisplayName" -Value "$AppName"
Set-ItemProperty -Path $UninstallRegPath -Name "DisplayVersion" -Value "$AppVersion"
Set-ItemProperty -Path $UninstallRegPath -Name "Publisher" -Value "$Publisher"
Set-ItemProperty -Path $UninstallRegPath -Name "InstallLocation" -Value "$InstallDir"
Set-ItemProperty -Path $UninstallRegPath -Name "DisplayIcon" -Value "$DesktopExe"
Set-ItemProperty -Path $UninstallRegPath -Name "UninstallString" -Value "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$UninstallPs1`""
Set-ItemProperty -Path $UninstallRegPath -Name "NoModify" -Value 1 -Type DWord
Set-ItemProperty -Path $UninstallRegPath -Name "NoRepair" -Value 1 -Type DWord

Write-Host ""
Write-Host "MasterMint installed successfully to:" -ForegroundColor Green
Write-Host "  $InstallDir" -ForegroundColor White
Write-Host ""
Write-Host "Shortcuts created on Desktop and Start Menu." -ForegroundColor Green
Write-Host "CLI 'mastermint' added to your User PATH (open a new terminal to use it)." -ForegroundColor Green

# Launch MasterMint Desktop automatically after install
Start-Process -FilePath $DesktopExe -WorkingDirectory $InstallDir
