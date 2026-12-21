; Optional Inno Setup 6 script for MasterMint (if ISCC.exe is installed)
[Setup]
AppId={{8F6D5A1C-4B3E-4E2A-9B1F-7C6D5E4F3A2B}
AppName=MasterMint
AppVersion=0.2.1
AppPublisher=MasterMint
DefaultDirName={localappdata}\Programs\MasterMint
DefaultGroupName=MasterMint
OutputDir=..\dist
OutputBaseFilename=MasterMint-Setup-Inno
SetupIconFile=..\assets\mastermint.ico
Compression=lzma2/max
SolidCompression=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Additional icons:"

[Files]
Source: "..\dist\mastermint-app.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\mastermint.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\MasterMint"; Filename: "{app}\mastermint-app.exe"
Name: "{group}\Uninstall MasterMint"; Filename: "{uninstallexe}"
Name: "{userdesktop}\MasterMint"; Filename: "{app}\mastermint-app.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\mastermint-app.exe"; Description: "Launch MasterMint"; Flags: nowait postinstall skipifsilent
