; PDFKitForge installer (Inno Setup 6). Per-user: no administrator rights needed.

#ifndef AppVersion
  #define AppVersion "1.0.0"
#endif
; The folder that holds the release build (scripts\package.ps1 passes CARGO_TARGET_DIR\release).
#ifndef BinDir
  #define BinDir "..\target\release"
#endif

[Setup]
AppId={{9C41E7B2-5A3D-4F18-B6E0-2D7A8C93F154}
AppName=PDFKitForge
AppVersion={#AppVersion}
AppVerName=PDFKitForge {#AppVersion}
AppPublisher=Zheer Khalid
AppPublisherURL=https://zheer.dev
AppSupportURL=https://github.com/zheerkhalid/pdfkitforge
AppUpdatesURL=https://github.com/zheerkhalid/pdfkitforge/releases
DefaultDirName={autopf}\PDFKitForge
DefaultGroupName=PDFKitForge
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=PDFKitForge-Setup
SetupIconFile=..\res\pdfkitforge.ico
UninstallDisplayIcon={app}\PDFKitForge.exe
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
LicenseFile=..\LICENSE
VersionInfoVersion={#AppVersion}
VersionInfoCompany=Zheer Khalid (zheer.dev)
VersionInfoDescription=PDFKitForge Setup
ChangesAssociations=yes

[Tasks]
Name: "contextmenu"; Description: "Add ""Open with PDFKitForge"" and ""Merge with PDFKitForge"" to the Explorer right-click menu"; GroupDescription: "Explorer:"
Name: "pdfassoc"; Description: "Offer PDFKitForge for PDF files in ""Open with"" (your default PDF program is not changed; you can pick PDFKitForge there yourself)"; GroupDescription: "Explorer:"; Flags: unchecked
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#BinDir}\PDFKitForge.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\NOTICE"; DestDir: "{app}"; DestName: "NOTICE.txt"; Flags: ignoreversion

[Icons]
Name: "{group}\PDFKitForge"; Filename: "{app}\PDFKitForge.exe"
Name: "{group}\Uninstall PDFKitForge"; Filename: "{uninstallexe}"
Name: "{autodesktop}\PDFKitForge"; Filename: "{app}\PDFKitForge.exe"; Tasks: desktopicon

[Registry]
; Optional (off by default): a per-user program ID and an "Open with" entry
; for .pdf. Windows keeps the user's chosen default PDF program.
Root: HKCU; Subkey: "Software\Classes\PDFKitForge.Document"; ValueType: string; ValueName: ""; ValueData: "PDF document"; Flags: uninsdeletekey; Tasks: pdfassoc
Root: HKCU; Subkey: "Software\Classes\PDFKitForge.Document\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\PDFKitForge.exe"",0"; Tasks: pdfassoc
Root: HKCU; Subkey: "Software\Classes\PDFKitForge.Document\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\PDFKitForge.exe"" ""%1"""; Tasks: pdfassoc
Root: HKCU; Subkey: "Software\Classes\.pdf\OpenWithProgids"; ValueType: string; ValueName: "PDFKitForge.Document"; ValueData: ""; Flags: uninsdeletevalue; Tasks: pdfassoc
Root: HKCU; Subkey: "Software\Classes\Applications\PDFKitForge.exe\SupportedTypes"; ValueType: string; ValueName: ".pdf"; ValueData: ""; Flags: uninsdeletekey; Tasks: pdfassoc
Root: HKCU; Subkey: "Software\PDFKitForge\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "PDFKitForge"; Flags: uninsdeletekey; Tasks: pdfassoc
Root: HKCU; Subkey: "Software\PDFKitForge\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "View, organise, sign and protect PDF files"; Tasks: pdfassoc
Root: HKCU; Subkey: "Software\PDFKitForge\Capabilities\FileAssociations"; ValueType: string; ValueName: ".pdf"; ValueData: "PDFKitForge.Document"; Tasks: pdfassoc
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "PDFKitForge"; ValueData: "Software\PDFKitForge\Capabilities"; Flags: uninsdeletevalue; Tasks: pdfassoc

[Run]
; The program writes the menu entries itself (HKCU\Software\Classes), the
; same way its Settings page does.
Filename: "{app}\PDFKitForge.exe"; Parameters: "--register-menu"; Flags: runhidden; Tasks: contextmenu
Filename: "{app}\PDFKitForge.exe"; Description: "{cm:LaunchProgram,PDFKitForge}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; Remove the menu entries however they were added (installer task or Settings).
Filename: "{app}\PDFKitForge.exe"; Parameters: "--unregister-menu"; Flags: runhidden; RunOnceId: "PDFKitForgeMenu"

[UninstallDelete]
Type: filesandordirs; Name: "{localappdata}\PDFKitForge\inbox"
Type: filesandordirs; Name: "{localappdata}\PDFKitForge\runtime"
Type: filesandordirs; Name: "{localappdata}\PDFKitForge\signatures"
Type: files; Name: "{localappdata}\PDFKitForge\settings.json"
Type: dirifempty; Name: "{localappdata}\PDFKitForge"
