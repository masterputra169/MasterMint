# MasterMint Windows Uninstaller Script
$ErrorActionPreference = "SilentlyContinue"

$InstallDir       = Join-Path $env:LOCALAPPDATA "Programs\MasterMint"
$StartMenuDir     = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\MasterMint"
$DesktopShortcut  = Join-Path ([Environment]::GetFolderPath("Desktop")) "MasterMint.lnk"
$UninstallRegPath = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\MasterMint"

Write-Host "Uninstalling MasterMint..." -ForegroundColor Yellow

# Stop running instances if any
Get-Process -Name "mastermint-app", "mastermint" -ErrorAction SilentlyContinue | Stop-Process -Force

# Remove shortcuts
if (Test-Path $DesktopShortcut) { Remove-Item -Force $DesktopShortcut }
if (Test-Path $StartMenuDir)    { Remove-Item -Recurse -Force $StartMenuDir }

# Remove from User PATH
$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
if (-not [string]::IsNullOrWhiteSpace($UserPath)) {
    $Filtered = ($UserPath -split ";") | Where-Object {
        -not [string]::IsNullOrWhiteSpace($_) -and ($_ -ne $InstallDir)
    }
    [Environment]::SetEnvironmentVariable("Path", ($Filtered -join ";"), "User")
}

# Remove Add/Remove Programs registry key
if (Test-Path $UninstallRegPath) {
    Remove-Item -Recurse -Force $UninstallRegPath
}

# Schedule removal of install folder (in case this script is running inside it)
if (Test-Path $InstallDir) {
    Start-Process -WindowStyle Hidden -FilePath "cmd.exe" -ArgumentList "/c ping 127.0.0.1 -n 3 > nul & rmdir /s /q `"$InstallDir`""
}

Write-Host "MasterMint has been uninstalled. (Your vault & SQLite database in %APPDATA%\MasterMint were preserved.)" -ForegroundColor Green
