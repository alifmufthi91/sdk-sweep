; Installs Sweep for the current user only, so it never needs administrator rights.
; Built by build.ps1, which passes VERSION, SOURCE and OUTPUT.
Unicode true
ManifestDPIAware true
!include MUI2.nsh
!include FileFunc.nsh

; Another name lets a test install live next to the real one without touching it.
!ifndef NAME
  !define NAME "Sweep"
!endif
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NAME}"

Name "${NAME}"
OutFile "${OUTPUT}"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\${NAME}"
InstallDirRegKey HKCU "${KEY}" "InstallLocation"
SetCompressor /SOLID lzma
BrandingText "Sweep ${VERSION}"
VIProductVersion "${VERSION}.0"
VIAddVersionKey ProductName "Sweep"
VIAddVersionKey ProductVersion "${VERSION}"
VIAddVersionKey FileDescription "Sweep installer"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey LegalCopyright ""

!define MUI_ICON "..\assets\sweep.ico"
!define MUI_UNICON "..\assets\sweep.ico"
!define MUI_ABORTWARNING
!define MUI_COMPONENTSPAGE_NODESC
!define MUI_FINISHPAGE_RUN "$INSTDIR\sweep.exe"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_COMPONENTS
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Asks to close Sweep while its file is in use. Without a window it gives up instead.
!macro WAIT_UNTIL_CLOSED
  check:
  IfFileExists "$INSTDIR\sweep.exe" 0 closed
  ClearErrors
  FileOpen $0 "$INSTDIR\sweep.exe" a
  IfErrors 0 free
  MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "Sweep is running. Close it and choose Retry." /SD IDCANCEL IDRETRY check
  SetErrorLevel 2
  Abort
  free:
  FileClose $0
  closed:
!macroend

Section "Sweep" MAIN
  SectionIn RO
  !insertmacro WAIT_UNTIL_CLOSED
  SetOutPath "$INSTDIR"
  File "/oname=sweep.exe" "${SOURCE}"
  File "/oname=Geist font license.txt" "..\assets\fonts\OFL.txt"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\sweep.exe"
  WriteRegStr HKCU "${KEY}" "DisplayName" "${NAME}"
  WriteRegStr HKCU "${KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\sweep.exe"
  WriteRegStr HKCU "${KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${KEY}" "EstimatedSize" "$0"
SectionEnd

Section /o "Desktop shortcut"
  CreateShortcut "$DESKTOP\${NAME}.lnk" "$INSTDIR\sweep.exe"
SectionEnd

Section "un.Sweep" UNMAIN
  SectionIn RO
  !insertmacro WAIT_UNTIL_CLOSED
  ; Only what was installed, by name. The folder goes only if nothing else is in it.
  Delete "$INSTDIR\sweep.exe"
  Delete "$INSTDIR\Geist font license.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${NAME}.lnk"
  Delete "$DESKTOP\${NAME}.lnk"
  DeleteRegKey HKCU "${KEY}"
SectionEnd

Section /o "un.Settings, Keep list and history" UNDATA
  Delete "$LOCALAPPDATA\${NAME}\settings.json"
  Delete "$LOCALAPPDATA\${NAME}\keep.json"
  Delete "$LOCALAPPDATA\${NAME}\history.jsonl"
  Delete "$LOCALAPPDATA\${NAME}\last-scan.json"
  Delete "$LOCALAPPDATA\${NAME}\licenses.txt"
  Delete "$LOCALAPPDATA\${NAME}\*.new"
  RMDir "$LOCALAPPDATA\${NAME}"
SectionEnd
