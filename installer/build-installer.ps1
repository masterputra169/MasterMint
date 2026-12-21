# Builds dist\MasterMint-Setup.exe (100% pure-Rust self-contained Windows Installer)
# Prerequisites: cargo build --release --bin mastermint-app --bin mastermint
$ErrorActionPreference = "Stop"

$RootDir    = Split-Path -Parent $PSScriptRoot
$ReleaseDir = Join-Path $RootDir "target\release"
$DistDir    = Join-Path $RootDir "dist"
$IconPath   = Join-Path $RootDir "assets\mastermint.ico"

New-Item -ItemType Directory -Force -Path $DistDir | Out-Null

$DesktopSrc = Join-Path $ReleaseDir "mastermint-app.exe"
$CliSrc     = Join-Path $ReleaseDir "mastermint.exe"

if (-not (Test-Path $DesktopSrc)) { throw "Missing $DesktopSrc — run cargo build --release first." }
if (-not (Test-Path $CliSrc))     { throw "Missing $CliSrc — run cargo build --release first." }

# 1. Copy standalone portable executables to dist\ (skip overwrite if same file is currently running)
foreach ($pair in @(
    @{ Src = $DesktopSrc; Name = "mastermint-app.exe" },
    @{ Src = $CliSrc;     Name = "mastermint.exe" }
)) {
    $Dst = Join-Path $DistDir $pair.Name
    $CopyNeeded = $true
    if (Test-Path $Dst) {
        $SrcHash = (Get-FileHash $pair.Src -Algorithm SHA256).Hash
        $DstHash = (Get-FileHash $Dst -Algorithm SHA256).Hash
        if ($SrcHash -eq $DstHash) { $CopyNeeded = $false }
    }
    if ($CopyNeeded) {
        Copy-Item -Force $pair.Src $Dst
    }
}

# 2. Optional: compile Windows icon & metadata resource (.res) for MasterMint-Setup.exe
$LinkArgs = @()
$TempRc   = $null
$TempRes  = $null

if (Test-Path $IconPath) {
    $RcExe = Get-Command rc.exe -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source
    if (-not $RcExe) {
        $KitCandidates = Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin" -Filter "rc.exe" -Recurse -ErrorAction SilentlyContinue |
            Where-Object { $_.FullName -match "\\x64\\rc\.exe$" } |
            Sort-Object FullName -Descending
        $RcExe = $KitCandidates | Select-Object -First 1 -ExpandProperty FullName
    }

    if ($RcExe) {
        $EscIcon = $IconPath.Replace("\", "\\")
        $TempRc  = Join-Path $env:TEMP "mastermint-setup.rc"
        $TempRes = Join-Path $env:TEMP "mastermint-setup.res"
        @"
1 ICON "$EscIcon"
1 VERSIONINFO
FILEVERSION 0,1,0,0
PRODUCTVERSION 0,1,0,0
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "MasterMint"
      VALUE "FileDescription", "MasterMint Setup Installer"
      VALUE "FileVersion", "0.2.2"
      VALUE "OriginalFilename", "MasterMint-Setup.exe"
      VALUE "ProductName", "MasterMint"
      VALUE "ProductVersion", "0.2.2"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 1200
  END
END
"@ | Set-Content -Path $TempRc -Encoding ASCII
        & $RcExe /nologo /fo $TempRes $TempRc
        if ($LASTEXITCODE -eq 0 -and (Test-Path $TempRes)) {
            Write-Host "Embedding MasterMint icon into Setup EXE using $RcExe" -ForegroundColor DarkCyan
            $LinkArgs += "-C"
            $LinkArgs += "link-arg=$TempRes"
        } else {
            Write-Warning "rc.exe failed to compile installer icon resource; building without embedded icon."
        }
    } else {
        Write-Warning "rc.exe not found; MasterMint-Setup.exe will be built without an embedded icon."
    }
}

# 3. Compile self-contained Rust installer embedding both release EXEs + uninstaller + icon
$SetupSrc = Join-Path $PSScriptRoot "setup.rs"
$SetupExe = Join-Path $DistDir "MasterMint-Setup.exe"

Write-Host "Compiling 100% pure-Rust installer -> $SetupExe ..." -ForegroundColor Cyan
& rustc --edition 2024 -O @LinkArgs $SetupSrc -o $SetupExe
$BuildExit = $LASTEXITCODE

if ($TempRc  -and (Test-Path $TempRc))  { Remove-Item -Force $TempRc -ErrorAction SilentlyContinue }
if ($TempRes -and (Test-Path $TempRes)) { Remove-Item -Force $TempRes -ErrorAction SilentlyContinue }

if ($BuildExit -ne 0) {
    throw "rustc failed to compile $SetupSrc (exit code $BuildExit)"
}

$PdbPath = Join-Path $DistDir "MasterMint-Setup.pdb"
if (Test-Path $PdbPath) { Remove-Item -Force $PdbPath }

Write-Host "Successfully built:" -ForegroundColor Green
Get-ChildItem $DistDir | Select-Object Name, @{N='SizeMB';E={[math]::Round($_.Length/1MB, 2)}}, LastWriteTime | Format-Table -AutoSize
