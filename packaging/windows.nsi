; Installs Jolt for the current user, without asking for an administrator's password. With `/S /D=<folder>` silently, over
; the version in that folder. windows.ps1 gives the names and files.
; The updater runs it twice: with `/UNPACK` it only writes the files, into a folder where they wait until Jolt has quit. Once
; the updater has moved them into place, `/PLACED` does the rest.

Unicode true
SetCompressor /SOLID lzma
ManifestDPIAware true
RequestExecutionLevel user

!include FileFunc.nsh
!include LogicLib.nsh
!include MUI2.nsh
!include x64.nsh

!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\${ID}"
!define APP_PATHS "Software\Microsoft\Windows\CurrentVersion\App Paths\${COMMAND}.exe"

Name "${NAME}"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\${NAME}"
; An earlier version may be in another folder.
InstallDirRegKey HKCU "${UNINSTALL}" "InstallLocation"
BrandingText " "

VIProductVersion "${NUMBERS}"
VIAddVersionKey "ProductName" "${NAME}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${NAME} Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "The Jolt authors"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_FINISHPAGE_RUN "$INSTDIR\jolt.exe"
!define MUI_FINISHPAGE_NOREBOOTSUPPORT
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
; The last page has a picture at its left. NSIS would stretch it on a scaled screen, so there is one for each scale.
!define MUI_WELCOMEFINISHPAGE_BITMAP "${PICTURES}\96.bmp"
!define MUI_PAGE_CUSTOMFUNCTION_PRE ChoosePicture
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Windows doesn't let go of a running program's file.
!macro WAIT_UNTIL_CLOSED
  ${DoWhile} ${FileExists} "$INSTDIR\jolt.exe"
    ClearErrors
    FileOpen $0 "$INSTDIR\jolt.exe" a
    ${IfNot} ${Errors}
      FileClose $0
      ${ExitDo}
    ${EndIf}
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "${NAME} is open. Close it, then try again." /SD IDCANCEL IDRETRY +3
    SetErrorLevel 2
    Quit
  ${Loop}
!macroend

; Windows on ARM runs the version for x64 too, but not the other way round.
!if ${MACHINE} == aarch64
  !define RUNS_HERE IsNativeARM64
  !define NEEDS "a PC with an ARM processor. There is another installer for this one"
!else
  !define RUNS_HERE RunningX64
  !define NEEDS "a 64-bit version of Windows"
!endif

Function .onInit
  ${IfNot} ${${RUNS_HERE}}
    MessageBox MB_OK|MB_ICONSTOP "${NAME} needs ${NEEDS}." /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}
FunctionEnd

!macro PICTURE DPI
  ${If} $0 >= ${DPI}
    File "/oname=$PLUGINSDIR\modern-wizard.bmp" "${PICTURES}\${DPI}.bmp"
  ${EndIf}
!macroend

Function ChoosePicture
  System::Call "user32::GetDpiForSystem() i.r0"
  !insertmacro PICTURE 120
  !insertmacro PICTURE 144
  !insertmacro PICTURE 168
  !insertmacro PICTURE 192
FunctionEnd

Section
  ${GetParameters} $1
  ${GetOptions} $1 "/PLACED" $2
  ${If} ${Errors}
    !insertmacro WAIT_UNTIL_CLOSED
    ClearErrors
    SetOutPath "$INSTDIR"
    File "${FILES}\jolt.exe"
    File "${FILES}\install.json"
    SetOutPath "$INSTDIR\bin"
    File "${FILES}\bin\${COMMAND}.exe"
    SetOutPath "$INSTDIR\licenses"
    File "${FILES}\licenses\*"
    WriteUninstaller "$INSTDIR\uninstall.exe"
    ${If} ${Errors}
      MessageBox MB_OK|MB_ICONSTOP "${NAME} could not be written to $INSTDIR." /SD IDOK
      SetErrorLevel 2
      Quit
    ${EndIf}
    ${GetOptions} $1 "/UNPACK" $2
    ${IfNot} ${Errors}
      Return
    ${EndIf}
  ${EndIf}

  ; It is also the folder that the shortcut starts Jolt in.
  SetOutPath "$INSTDIR"
  CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\jolt.exe"
  WriteRegStr HKCU "${APP_PATHS}" "" "$INSTDIR\jolt.exe"

  ; The command for terminals. Only once, so that an update doesn't bring back what the user took out.
  ReadRegStr $0 HKCU "${UNINSTALL}" "AddedToPath"
  ${If} $0 == ""
    nsExec::Exec '"$INSTDIR\bin\${COMMAND}.exe" --add-to-path'
    Pop $0
    WriteRegStr HKCU "${UNINSTALL}" "AddedToPath" "yes"
  ${EndIf}

  ; The list of installed apps, which winget reads too.
  WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "${NAME}"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\jolt.exe"
  WriteRegStr HKCU "${UNINSTALL}" "Publisher" "The Jolt authors"
  WriteRegStr HKCU "${UNINSTALL}" "URLInfoAbout" "https://jolteditor.com"
  WriteRegStr HKCU "${UNINSTALL}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL}" "EstimatedSize" ${KILOBYTES}
  WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
SectionEnd

; Only what was installed: the folder may be one with other files. The settings stay.
Section "Uninstall"
  !insertmacro WAIT_UNTIL_CLOSED
  nsExec::Exec '"$INSTDIR\bin\${COMMAND}.exe" --remove-from-path'
  Pop $0
  Delete "$INSTDIR\bin\${COMMAND}.exe"
  RMDir "$INSTDIR\bin"
  Delete "$INSTDIR\jolt.exe"
  Delete "$INSTDIR\install.json"
  Delete "$INSTDIR\uninstall.exe"
  RMDir /r "$INSTDIR\licenses"
  ; Of an update that was not installed.
  RMDir /r "$INSTDIR\.update"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${NAME}.lnk"
  DeleteRegKey HKCU "${APP_PATHS}"
  DeleteRegKey HKCU "${UNINSTALL}"
SectionEnd
