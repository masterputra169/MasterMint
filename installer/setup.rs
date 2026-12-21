//! MasterMint Windows Setup Installer (100% Pure Rust)
//! Embeds `mastermint-app.exe`, `mastermint.exe`, and `uninstall.ps1` directly,
//! installs into `%LOCALAPPDATA%\Programs\MasterMint`, creates Desktop & Start Menu
//! shortcuts, adds `mastermint` to User PATH, registers Windows Add/Remove Programs,
//! and launches MasterMint Desktop.

use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::{Command, ExitCode};

const DESKTOP_EXE: &[u8] = include_bytes!("../dist/mastermint-app.exe");
const CLI_EXE: &[u8] = include_bytes!("../dist/mastermint.exe");
const UNINSTALL_PS1: &[u8] = include_bytes!("uninstall.ps1");

const APP_VERSION: &str = "0.2.2";

fn main() -> ExitCode {
    match run_install() {
        Ok(install_dir) => {
            println!();
            println!("====================================================");
            println!("  MasterMint v{APP_VERSION} installed successfully!");
            println!("  Location : {}", install_dir.display());
            println!("  Desktop  : Shortcut 'MasterMint' created");
            println!("  CLI/MCP  : 'mastermint' added to User PATH");
            println!("====================================================");
            println!("Launching MasterMint Desktop...");

            let app_path = install_dir.join("mastermint-app.exe");
            let _ = Command::new(&app_path).current_dir(&install_dir).spawn();
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("\n[ERROR] Installation failed: {err}");
            eprint!("Press Enter to close...");
            let _ = io::stderr().flush();
            let mut buf = String::new();
            let _ = io::stdin().read_line(&mut buf);
            ExitCode::FAILURE
        }
    }
}

fn run_install() -> Result<PathBuf, String> {
    println!("====================================================");
    println!("  MasterMint v{APP_VERSION} — Windows Installer");
    println!("====================================================");

    let local_app_data = env::var("LOCALAPPDATA")
        .map_err(|_| "LOCALAPPDATA environment variable not found".to_string())?;
    let install_dir = PathBuf::from(&local_app_data)
        .join("Programs")
        .join("MasterMint");

    println!("[1/4] Creating directory: {}", install_dir.display());
    fs::create_dir_all(&install_dir)
        .map_err(|e| format!("Failed to create {}: {e}", install_dir.display()))?;

    // Best-effort stop running instances so executables can be overwritten cleanly
    for img in ["mastermint-app.exe", "mastermint.exe"] {
        let _ = Command::new("taskkill").args(["/F", "/IM", img]).output();
    }

    println!("[2/4] Extracting MasterMint Desktop & CLI binaries...");
    fs::write(install_dir.join("mastermint-app.exe"), DESKTOP_EXE)
        .map_err(|e| format!("Failed to write mastermint-app.exe: {e}"))?;
    fs::write(install_dir.join("mastermint.exe"), CLI_EXE)
        .map_err(|e| format!("Failed to write mastermint.exe: {e}"))?;
    fs::write(install_dir.join("uninstall.ps1"), UNINSTALL_PS1)
        .map_err(|e| format!("Failed to write uninstall.ps1: {e}"))?;

    println!("[3/4] Creating Desktop & Start Menu shortcuts, updating User PATH...");
    let install_str = install_dir.to_string_lossy().replace('\'', "''");
    let ps_script = format!(
        r#"
$ErrorActionPreference = 'Stop'
$InstallDir   = '{install_str}'
$DesktopExe   = Join-Path $InstallDir 'mastermint-app.exe'
$UninstallPs1 = Join-Path $InstallDir 'uninstall.ps1'

$WshShell = New-Object -ComObject WScript.Shell

$StartMenuDir = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\MasterMint'
New-Item -ItemType Directory -Force -Path $StartMenuDir | Out-Null

$s1 = $WshShell.CreateShortcut((Join-Path $StartMenuDir 'MasterMint.lnk'))
$s1.TargetPath = $DesktopExe
$s1.WorkingDirectory = $InstallDir
$s1.Description = 'MasterMint - Native Rust EVM NFT Minting Suite'
$s1.Save()

$s2 = $WshShell.CreateShortcut((Join-Path $StartMenuDir 'Uninstall MasterMint.lnk'))
$s2.TargetPath = 'powershell.exe'
$s2.Arguments = "-NoProfile -ExecutionPolicy Bypass -File `"$UninstallPs1`""
$s2.WorkingDirectory = $InstallDir
$s2.Description = 'Uninstall MasterMint'
$s2.Save()

$DesktopDir = [Environment]::GetFolderPath('Desktop')
if (-not [string]::IsNullOrWhiteSpace($DesktopDir) -and (Test-Path $DesktopDir)) {{
    $s3 = $WshShell.CreateShortcut((Join-Path $DesktopDir 'MasterMint.lnk'))
    $s3.TargetPath = $DesktopExe
    $s3.WorkingDirectory = $InstallDir
    $s3.Description = 'MasterMint - Native Rust EVM NFT Minting Suite'
    $s3.Save()
}}

$UserPath = [Environment]::GetEnvironmentVariable('Path', 'User')
$Entries = @()
if (-not [string]::IsNullOrWhiteSpace($UserPath)) {{
    $Entries = $UserPath -split ';' | Where-Object {{ -not [string]::IsNullOrWhiteSpace($_) }}
}}
if ($Entries -notcontains $InstallDir) {{
    [Environment]::SetEnvironmentVariable('Path', (($Entries + $InstallDir) -join ';'), 'User')
}}

$Reg = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\MasterMint'
New-Item -Path $Reg -Force | Out-Null
Set-ItemProperty -Path $Reg -Name 'DisplayName' -Value 'MasterMint'
Set-ItemProperty -Path $Reg -Name 'DisplayVersion' -Value '{APP_VERSION}'
Set-ItemProperty -Path $Reg -Name 'Publisher' -Value 'MasterMint'
Set-ItemProperty -Path $Reg -Name 'InstallLocation' -Value $InstallDir
Set-ItemProperty -Path $Reg -Name 'DisplayIcon' -Value $DesktopExe
Set-ItemProperty -Path $Reg -Name 'UninstallString' -Value "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$UninstallPs1`""
Set-ItemProperty -Path $Reg -Name 'NoModify' -Value 1 -Type DWord
Set-ItemProperty -Path $Reg -Name 'NoRepair' -Value 1 -Type DWord
"#
    );

    println!("[4/4] Registering MasterMint in Windows Apps & Features...");
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps_script])
        .output()
        .map_err(|e| format!("Failed to invoke PowerShell: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Post-install registration failed: {stderr}"));
    }

    Ok(install_dir)
}
