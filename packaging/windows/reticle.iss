#ifndef AppVersion
  #define AppVersion "0.1.15"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\dist\windows\reticle"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\dist\windows"
#endif

[Setup]
AppId={{8F3B1A62-5C47-4D29-9A8E-7E4C2B0D9F15}
AppName=Reticle
AppVersion={#AppVersion}
AppPublisher=novakr12
AppPublisherURL=https://github.com/novakr12/reticle
DefaultDirName={autopf}\Reticle
DefaultGroupName=Reticle
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=force
SetupIconFile=..\..\assets\reticle.ico
UninstallDisplayIcon={app}\reticle.exe
OutputDir={#OutputDir}
OutputBaseFilename=reticle-{#AppVersion}-x86_64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Reticle"; Filename: "{app}\reticle.exe"; AppUserModelID: "io.github.novakr12.Reticle"
Name: "{autodesktop}\Reticle"; Filename: "{app}\reticle.exe"; Tasks: desktopicon; AppUserModelID: "io.github.novakr12.Reticle"
