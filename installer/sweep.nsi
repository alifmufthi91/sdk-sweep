; Installs SDK Sweep for the current user only, so it never needs administrator rights.
; Built by build.ps1, which passes VERSION, SOURCE and OUTPUT.
Unicode true
ManifestDPIAware true
!include MUI2.nsh
!include FileFunc.nsh

; Used for folders and the registry. The app was called Sweep before, and keeping this name
; lets an update replace that version and find its settings.
; Another name lets a test install live next to the real one without touching it.
!ifndef NAME
  !define NAME "Sweep"
!endif
; What people see.
!ifndef TITLE
  !define TITLE "SDK Sweep"
!endif
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NAME}"

Name "${TITLE}"
OutFile "${OUTPUT}"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\${NAME}"
InstallDirRegKey HKCU "${KEY}" "InstallLocation"
SetCompressor /SOLID lzma
BrandingText "SDK Sweep ${VERSION}"
VIProductVersion "${VERSION}.0"
VIAddVersionKey ProductName "SDK Sweep"
VIAddVersionKey ProductVersion "${VERSION}"
VIAddVersionKey FileDescription "SDK Sweep installer"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey LegalCopyright "Copyright 2026 Kienz, Apache License 2.0"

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

; Asks to close it while its file is in use. Without a window it gives up instead.
!macro WAIT_UNTIL_CLOSED
  check:
  IfFileExists "$INSTDIR\sweep.exe" 0 closed
  ClearErrors
  FileOpen $0 "$INSTDIR\sweep.exe" a
  IfErrors 0 free
  MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "SDK Sweep is running. Close it and choose Retry." /SD IDCANCEL IDRETRY check
  SetErrorLevel 2
  Abort
  free:
  FileClose $0
  closed:
!macroend

; Set by SDK Sweep when it updates itself. It is about to close then, and opens again at the end.
Var Update

Function .onInit
  StrCpy $Update 0
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/UPDATE" $1
  IfErrors done
  StrCpy $Update 1
  done:
FunctionEnd

Function .onInstSuccess
  StrCmp $Update 1 0 done
  Exec '"$INSTDIR\sweep.exe"'
  done:
FunctionEnd

Section "SDK Sweep" MAIN
  SectionIn RO
  StrCmp $Update 1 0 not_waiting
  ; At most 30 seconds.
  StrCpy $1 0
  wait:
  ClearErrors
  FileOpen $0 "$INSTDIR\sweep.exe" a
  IfErrors 0 closed_itself
  IntOp $1 $1 + 1
  IntCmp $1 120 not_waiting 0 not_waiting
  Sleep 250
  Goto wait
  closed_itself:
  FileClose $0
  not_waiting:
  !insertmacro WAIT_UNTIL_CLOSED
  SetOutPath "$INSTDIR"
  File "/oname=sweep.exe" "${SOURCE}"
  File "/oname=License.txt" "..\LICENSE"
  File "/oname=Notice.txt" "..\NOTICE"
  File "/oname=Geist font license.txt" "..\assets\fonts\OFL.txt"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  ; Shortcuts of versions under the old name are replaced by new ones.
  Delete "$SMPROGRAMS\${NAME}.lnk"
  CreateShortcut "$SMPROGRAMS\${TITLE}.lnk" "$INSTDIR\sweep.exe"
  IfFileExists "$DESKTOP\${NAME}.lnk" 0 no_old_shortcut
  Delete "$DESKTOP\${NAME}.lnk"
  CreateShortcut "$DESKTOP\${TITLE}.lnk" "$INSTDIR\sweep.exe"
  no_old_shortcut:
  WriteRegStr HKCU "${KEY}" "DisplayName" "${TITLE}"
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
  CreateShortcut "$DESKTOP\${TITLE}.lnk" "$INSTDIR\sweep.exe"
SectionEnd

Section "un.SDK Sweep" UNMAIN
  SectionIn RO
  !insertmacro WAIT_UNTIL_CLOSED
  ; Only what was installed, by name. The folder goes only if nothing else is in it.
  Delete "$INSTDIR\sweep.exe"
  Delete "$INSTDIR\License.txt"
  Delete "$INSTDIR\Notice.txt"
  Delete "$INSTDIR\Geist font license.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${TITLE}.lnk"
  Delete "$DESKTOP\${TITLE}.lnk"
  DeleteRegKey HKCU "${KEY}"
SectionEnd

Section /o "un.Settings, Keep list and history" UNDATA
  Delete "$LOCALAPPDATA\${NAME}\settings.json"
  Delete "$LOCALAPPDATA\${NAME}\keep.json"
  Delete "$LOCALAPPDATA\${NAME}\history.jsonl"
  Delete "$LOCALAPPDATA\${NAME}\last-scan.json"
  Delete "$LOCALAPPDATA\${NAME}\licenses.txt"
  Delete "$LOCALAPPDATA\${NAME}\update.txt"
  Delete "$LOCALAPPDATA\${NAME}\update\SDK-Sweep-Setup-*.exe"
  RMDir "$LOCALAPPDATA\${NAME}\update"
  Delete "$LOCALAPPDATA\${NAME}\*.new"
  RMDir "$LOCALAPPDATA\${NAME}"
SectionEnd
