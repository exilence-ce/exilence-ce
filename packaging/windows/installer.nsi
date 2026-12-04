Unicode True
RequestExecutionLevel user

!include "MUI2.nsh"

Name "Exilence CE NG"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Exilence CE NG"
InstallDirRegKey HKCU "Software\Exilence CE NG" "InstallDir"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_ABORTWARNING

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "Install"
  ; Stop any running instance (including Tauri or tray-minimized GPUI) so the
  ; executable can be replaced in place during autoupdate.
  nsExec::ExecToLog 'taskkill /F /IM exilence-ce-ng.exe'

  SetOutPath "$INSTDIR"
  File "/oname=exilence-ce-ng.exe" "${BINARY}"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateShortcut "$SMPROGRAMS\Exilence CE NG.lnk" "$INSTDIR\exilence-ce-ng.exe"
  CreateShortcut "$DESKTOP\Exilence CE NG.lnk" "$INSTDIR\exilence-ce-ng.exe"

  ; Deep link scheme `exilence-ce-ng://`.
  WriteRegStr HKCU "Software\Classes\exilence-ce-ng" "" "URL:Exilence CE NG"
  WriteRegStr HKCU "Software\Classes\exilence-ce-ng" "URL Protocol" ""
  WriteRegStr HKCU "Software\Classes\exilence-ce-ng\DefaultIcon" "" "$INSTDIR\exilence-ce-ng.exe,0"
  WriteRegStr HKCU "Software\Classes\exilence-ce-ng\shell\open\command" "" '"$INSTDIR\exilence-ce-ng.exe" "%1"'

  WriteRegStr HKCU "Software\Exilence CE NG" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Exilence CE NG" "DisplayName" "Exilence CE NG"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Exilence CE NG" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Exilence CE NG" "Publisher" "Exilence CE"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Exilence CE NG" "DisplayIcon" "$INSTDIR\exilence-ce-ng.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Exilence CE NG" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Exilence CE NG" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Exilence CE NG" "NoRepair" 1

  Exec '"$INSTDIR\exilence-ce-ng.exe"'
SectionEnd

Section "Uninstall"
  nsExec::ExecToLog 'taskkill /F /IM exilence-ce-ng.exe'

  Delete "$INSTDIR\exilence-ce-ng.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\Exilence CE NG.lnk"
  Delete "$DESKTOP\Exilence CE NG.lnk"

  DeleteRegKey HKCU "Software\Classes\exilence-ce-ng"
  DeleteRegKey HKCU "Software\Exilence CE NG"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Exilence CE NG"
SectionEnd
