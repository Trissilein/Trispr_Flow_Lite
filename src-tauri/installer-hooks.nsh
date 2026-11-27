; Models folder page, shown right after the install location (the `Page custom ModelsPage ModelsPageLeave` line lives in
; installer/installer.nsi: hooks are included above Tauri's own pages, so a Page line here would come first). One text
; field with the default already in it, a Browse button; most people click Next. Skipped by a
; passive (self-update) install, which keeps the folder in the app's settings. A silent install takes
; /MODELSDIR=<folder> or the default. Nothing is created here: the app does it (`--setup --dir`).
!include nsDialogs.nsh
!include LogicLib.nsh

Var ModelsDir
Var ModelsDirText

Function ModelsPage
  ${GetOptions} $CMDLINE "/P" $R0
  ${IfNot} ${Errors}
    Abort
  ${EndIf}
  !insertmacro MUI_HEADER_TEXT "Whisper models folder" "Where the Whisper speech engine and models are kept."
  ; The user's own folder from the environment: $LOCALAPPDATA follows the shell context, which is "all users" here
  ; (it gave C:\ProgramData), while the app always uses the user's folder.
  ReadEnvStr $R9 LOCALAPPDATA
  ${If} $ModelsDir == ""
    StrCpy $ModelsDir "$R9\TrisprFlowLite\components"
  ${EndIf}
  nsDialogs::Create 1018
  Pop $0
  ${If} $0 == error
    Abort
  ${EndIf}
  ${NSD_CreateLabel} 0 0 100% 50u "Speech recognition runs on Whisper. After the installation the$\r$\nwhisper.cpp engine (15 MB) and a Whisper model (about 1.6 GB) are$\r$\ndownloaded into this folder. Most people just click Next.$\r$\n$\r$\nAlready have Whisper models (ggml-*.bin)? Choose their folder:$\r$\nthey are found and used where they are."
  Pop $0
  ${NSD_CreateText} 0 60u 76% 12u "$ModelsDir"
  Pop $ModelsDirText
  ${NSD_CreateBrowseButton} 79% 59u 21% 14u "Browse..."
  Pop $0
  ${NSD_OnClick} $0 ModelsBrowse
  nsDialogs::Show
FunctionEnd

Function ModelsBrowse
  nsDialogs::SelectFolderDialog "Choose the folder for the Whisper engine and models" "$ModelsDir"
  Pop $0
  ${If} $0 != error
    ${NSD_SetText} $ModelsDirText $0
  ${EndIf}
FunctionEnd

Function ModelsPageLeave
  ${NSD_GetText} $ModelsDirText $ModelsDir
FunctionEnd

; After the files are copied: the app downloads and checks what it needs (`--setup`, no window; its progress lines
; land in the details view). A missing network or a failed download never fails the installation: the app finishes
; it from its Setup page.
!macro NSIS_HOOK_POSTINSTALL
  SetShellVarContext current
  ${If} $ModelsDir == ""
    ${GetOptions} $CMDLINE "/MODELSDIR=" $ModelsDir
  ${EndIf}
  StrCpy $R1 ""
  ; The default needs no argument (and must not undo a folder chosen in the app earlier).
  ReadEnvStr $R9 LOCALAPPDATA
  ${If} $ModelsDir == "$R9\TrisprFlowLite\components"
    StrCpy $ModelsDir ""
  ${EndIf}
  ${If} $ModelsDir != ""
    ; A trailing backslash would escape the closing quote of the argument.
    StrCpy $R2 $ModelsDir 1 -1
    ${If} $R2 == "\"
      StrCpy $ModelsDir "$ModelsDir\"
    ${EndIf}
    StrCpy $R1 ' --dir "$ModelsDir"'
  ${EndIf}
  DetailPrint "Downloading the speech engine and model. This can take a few minutes."
  nsExec::ExecToLog '"$INSTDIR\${MAINBINARYNAME}.exe" --setup$R1'
  Pop $0
  ${If} $0 != 0
    DetailPrint "Setup is not finished (code $0). The app finishes it from its Setup page."
  ${EndIf}
!macroend

; Uninstall: the box on the confirm page ("Also remove my history, settings and downloaded models (not a folder you
; chose)", off by default, never set by a silent or passive uninstall) already makes Tauri remove the folders named
; after the identifier (WebView profile; Tauri's template uses RmDir /r there, a link in that folder is unlikely).
; This adds the app's own data folder, which has another name. A models folder the user chose lies outside it (the
; app refuses a folder inside its data folder) and is never touched.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    SetShellVarContext current
    ; Not `RmDir /r`: it follows junctions and symlinks and would delete what a link inside the folder points to
    ; (a model store on another drive, or, in an all-users uninstall run as administrator, a protected folder).
    ; `rd /s` removes a link, never its target. nsExec runs it without a console window.
    nsExec::Exec '"$SYSDIR\cmd.exe" /d /c rd /s /q "$LOCALAPPDATA\TrisprFlowLite"'
    Pop $0
  ${EndIf}
!macroend
