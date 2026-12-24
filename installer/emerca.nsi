Unicode True
RequestExecutionLevel user
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "WinMessages.nsh"
!define APPKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Emerca"
!define VERSION "0.1.0"
Name "EMERCA ${VERSION}"
BrandingText "Emerca-JS   /   Engineered for execution."
OutFile "..\target\dist\EMERCA-${VERSION}-windows-x64-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\Emerca"
SetCompressor /SOLID lzma
VIProductVersion "0.1.0.0"
VIAddVersionKey "ProductName" "EMERCA"
VIAddVersionKey "FileDescription" "EMERCA package manager installer"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "Emerca-JS  |  AGPL-3.0-only"
!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TITLE "EMERCA$\r$\nEngineered for execution."
!define MUI_WELCOMEPAGE_TEXT "Install the EMERCA package manager for your account.$\r$\n$\r$\nSetup adds the command to your user PATH. Your projects, caches and other package managers stay in place.$\r$\n$\r$\nNode.js is required for JavaScript execution."
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "..\LICENSE"
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_TEXT "Open a new terminal and run emerca --version to verify installation.$\r$\n$\r$\nUse emerca --help to explore commands. Restart existing terminal applications to refresh PATH."
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Read the unexpanded registry value in PowerShell to avoid NSIS string limits.
!macro PathChange action
 nsExec::ExecToStack `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command "$$ErrorActionPreference = 'Stop'; $$k=[Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $$true); $$v=$$k.GetValue('Path','',1); $$d=Join-Path $$env:LOCALAPPDATA 'Programs\Emerca'; $$p=$$v.Split(';'); ${action}; $$k.SetValue('Path',$$v,[Microsoft.Win32.RegistryValueKind]::ExpandString)"`
 Pop $0
 Pop $1
 ${If} $0 != 0
 ${AndIf} $0 != 10
  MessageBox MB_OK|MB_ICONSTOP "Unable to update your user PATH. Close open applications and retry." /SD IDOK
  SetErrorLevel 1
  Abort
 ${EndIf}
 SendMessage ${HWND_BROADCAST} ${WM_SETTINGCHANGE} 0 "STR:Environment" /TIMEOUT=3000
!macroend

Section "EMERCA"
 StrCpy $INSTDIR "$LOCALAPPDATA\Programs\Emerca"
 SetOutPath "$INSTDIR"
 DetailPrint "Installing EMERCA for the current user"
 File "..\target\release\emercax.exe"
 File "..\target\release\emerca.exe"
 File "..\LICENSE"
 File "..\README.md"
 WriteUninstaller "$INSTDIR\Uninstall.exe"
 WriteRegStr HKCU "${APPKEY}" "DisplayName" "EMERCA"
 WriteRegStr HKCU "${APPKEY}" "DisplayVersion" "${VERSION}"
 WriteRegStr HKCU "${APPKEY}" "Publisher" "Emerca-JS"
 WriteRegStr HKCU "${APPKEY}" "InstallLocation" "$INSTDIR"
 WriteRegStr HKCU "${APPKEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
 WriteRegDWORD HKCU "${APPKEY}" "NoModify" 1
 WriteRegDWORD HKCU "${APPKEY}" "NoRepair" 1
 DetailPrint "Registering the emerca command"
 !insertmacro PathChange "if ($$p -contains $$d) {exit 10}; if ($$v.Length) {$$v+=';'}; $$v+=$$d"
 ${If} $0 == 0
  WriteRegDWORD HKCU "${APPKEY}" "AddedPath" 1
 ${EndIf}
SectionEnd

Section "Uninstall"
 StrCpy $INSTDIR "$LOCALAPPDATA\Programs\Emerca"
 ReadRegDWORD $2 HKCU "${APPKEY}" "AddedPath"
 ${If} $2 == 1
  !insertmacro PathChange "$$v=($$p -ne $$d) -join ';'"
 ${EndIf}
 Delete "$INSTDIR\emercax.exe"
 Delete "$INSTDIR\emerca.exe"
 Delete "$INSTDIR\README.md"
 Delete "$INSTDIR\LICENSE"
 Delete "$INSTDIR\Uninstall.exe"
 RMDir "$INSTDIR"
 DeleteRegKey HKCU "${APPKEY}"
SectionEnd
