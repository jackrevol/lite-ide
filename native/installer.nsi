Unicode True
!include "MUI2.nsh"
!include "FileFunc.nsh"
Name "Lite IDE"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\Lite IDE Native"
RequestExecutionLevel user
SetCompressor /SOLID lzma
Icon "..\resources\icon.ico"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Lite IDE"
VIAddVersionKey "FileDescription" "Lite IDE"
VIAddVersionKey "LegalCopyright" "MIT"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
!define MUI_FINISHPAGE_RUN "$INSTDIR\Lite IDE.exe"
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Korean"
!define APPKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\LiteIDE.Native"
Section
  SetOutPath "$INSTDIR"
  File "/oname=Lite IDE.exe" "${BINARY}"
  WriteUninstaller "$INSTDIR\Uninstall Lite IDE.exe"
  CreateShortcut "$SMPROGRAMS\Lite IDE Native.lnk" "$INSTDIR\Lite IDE.exe"
  WriteRegStr HKCU "${APPKEY}" "DisplayName" "Lite IDE Native"
  WriteRegStr HKCU "${APPKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${APPKEY}" "UninstallString" '"$INSTDIR\Uninstall Lite IDE.exe"'
  WriteRegStr HKCU "${APPKEY}" "DisplayIcon" "$INSTDIR\Lite IDE.exe"
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "--force-run" $1
  IfErrors +2
  Exec '"$INSTDIR\Lite IDE.exe"'
SectionEnd
Section "Uninstall"
  Delete "$SMPROGRAMS\Lite IDE Native.lnk"
  Delete "$INSTDIR\Lite IDE.exe"
  Delete "$INSTDIR\Uninstall Lite IDE.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${APPKEY}"
  DeleteRegKey HKCU "Software\Classes\AppUserModelId\dev.jackrevol.liteide.native"
SectionEnd
