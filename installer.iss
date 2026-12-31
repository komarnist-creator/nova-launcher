; Установщик nova (Inno Setup 6)

[Setup]
AppId={{6F1C2A9E-4B7D-4E53-9C1A-2D8B5E0F7A31}
AppName=nova launcher
; без номера версии: в установщике и списке программ пишется только название
AppVerName=nova launcher
AppPublisher=nova
; та же папка, что использует сам лаунчер; права администратора не нужны
DefaultDirName={localappdata}\nova
PrivilegesRequired=lowest
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableWelcomePage=no
DisableReadyPage=no
WizardStyle=modern
SetupIconFile=nova.ico
UninstallDisplayIcon={app}\nova.exe
OutputDir=output
OutputBaseFilename=nova-setup
Compression=lzma2
SolidCompression=yes

[Languages]
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"

[Tasks]
Name: "desktopicon"; Description: "Создать ярлык на рабочем столе"

[Files]
Source: "target\release\nova.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\nova launcher"; Filename: "{app}\nova.exe"
Name: "{userdesktop}\nova launcher"; Filename: "{app}\nova.exe"; Tasks: desktopicon

[InstallDelete]
; ярлыки со старым названием
Type: files; Name: "{userdesktop}\nova.lnk"
Type: files; Name: "{userprograms}\nova.lnk"

[Registry]
; убираем старую запись об удалении от прошлых версий, чтобы nova не было в списке дважды
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Uninstall\nova"; ValueType: none; Flags: deletekey

[Run]
Filename: "{app}\nova.exe"; Description: "Запустить nova launcher"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\nova.exe"; Parameters: "--uninstall"; Flags: waituntilterminated; RunOnceId: "cleanup"

[UninstallDelete]
Type: files; Name: "{userdesktop}\nova launcher.lnk"
Type: files; Name: "{app}\nova.log"
Type: filesandordirs; Name: "{app}\redist"
Type: dirifempty; Name: "{app}"
