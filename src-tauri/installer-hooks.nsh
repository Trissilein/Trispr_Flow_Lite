; Models folder page, shown right after the install location (the `Page custom ModelsPage ModelsPageLeave` line lives in
; installer/installer.nsi: hooks are included above Tauri's own pages, so a Page line here would come first). The page
; searches for models first (timer, "Searching..." text), then shows radios (use found / fresh copy) or one folder
; field, plus Browse. Skipped by a passive (self-update) install, which keeps the folder in the app's settings. A silent
; install takes /MODELSDIR=<folder> or the default. Nothing is created here: the app does it (`--setup --dir`).
!include nsDialogs.nsh
!include LogicLib.nsh

Var ModelsDir
Var ModelsDirText
Var ModelsNoteLbl
Var FindArgs
Var FindOk
Var ModelsPick
Var ModelsFound
Var ModelsFoundName
Var ModelsDefault
Var ModelsSearched
Var ModelsSearchLbl
Var ModelsRadioFound
Var ModelsRadioFresh
Var SetupFailed

; Asks the app's own exe where Whisper models already are (`--find-models`, no window; it is on the page before the
; files are installed, so FindModelsExtract in installer.nsi unpacks a copy into $PLUGINSDIR first). In: $FindArgs
; (empty = the likely places, ` --dir "<folder>"` = that folder). Out: $R1 model name, $R2 folder (both empty when
; nothing was found), $FindOk 1 when the helper ran to the end. At most 4 s (the helper stops itself after 3);
; on any error nothing is found and the page keeps its default.
Function FindModels
  StrCpy $R1 ""
  StrCpy $R2 ""
  StrCpy $FindOk 0
  Call FindModelsExtract
  nsExec::ExecToStack /TIMEOUT=4000 '"$PLUGINSDIR\tfl-find.exe" --find-models$FindArgs'
  Pop $0
  Pop $1
  ${If} $0 != 0
    Return
  ${EndIf}
  StrCpy $FindOk 1
  ; The line is `<model>|<folder>`, then a line break.
  StrCpy $3 0
  ${Do}
    StrCpy $4 $1 1 $3
    ${If} $4 == ""
      Return
    ${EndIf}
    ${If} $4 == "|"
      ${Break}
    ${EndIf}
    IntOp $3 $3 + 1
  ${Loop}
  StrCpy $R1 $1 $3
  IntOp $3 $3 + 1
  StrCpy $R2 $1 "" $3
  ${Do}
    StrCpy $4 $R2 1 -1
    ${If} $4 != "$\r"
    ${AndIf} $4 != "$\n"
    ${Break}
    ${EndIf}
    StrCpy $R2 $R2 -1
  ${Loop}
  ; A garbled path (non-ASCII output) or a vanished folder is no result.
  ${IfNot} ${FileExists} "$R2\*.*"
    StrCpy $R1 ""
    StrCpy $R2 ""
  ${EndIf}
FunctionEnd

; The page opens at once with a "Searching..." line; the search (`--find-models`, up to 4 s) runs from a one-shot timer
; after the page is on screen, with Back and Next disabled meanwhile, then the controls are built: with a find, two
; radio buttons (use it / download a fresh copy), else the plain folder field. Radios fill the field, Browse clears
; them; the Leave function reads radios first, then the field.
Function ModelsPage
  ${GetOptions} $CMDLINE "/P" $R0
  ${IfNot} ${Errors}
    Abort
  ${EndIf}
  !insertmacro MUI_HEADER_TEXT "Whisper models folder" "Where the Whisper speech engine and models are kept."
  ; The user's own folder from the environment: $LOCALAPPDATA follows the shell context, which is "all users" here
  ; (it gave C:\ProgramData), while the app always uses the user's folder.
  ReadEnvStr $R9 LOCALAPPDATA
  StrCpy $ModelsDefault "$R9\TrisprFlowLite\components"
  ${If} $ModelsDir == ""
    StrCpy $ModelsDir $ModelsDefault
  ${EndIf}
  nsDialogs::Create 1018
  Pop $0
  ${If} $0 == error
    Abort
  ${EndIf}
  ${If} $ModelsSearched = 1
    Call ModelsBuild
  ${Else}
    ${NSD_CreateLabel} 0 0 100% 24u "Searching for existing Whisper models..."
    Pop $ModelsSearchLbl
    GetDlgItem $0 $HWNDPARENT 1
    EnableWindow $0 0
    GetDlgItem $0 $HWNDPARENT 3
    EnableWindow $0 0
    ${NSD_CreateTimer} ModelsSearchTick 50
  ${EndIf}
  nsDialogs::Show
FunctionEnd

Function ModelsSearchTick
  ${NSD_KillTimer} ModelsSearchTick
  StrCpy $FindArgs ""
  Call FindModels
  StrCpy $ModelsSearched 1
  ${If} $R2 != ""
    StrCpy $ModelsFound $R2
    StrCpy $ModelsFoundName $R1
    ; the found folder is the default choice
    StrCpy $ModelsDir $R2
  ${EndIf}
  ShowWindow $ModelsSearchLbl ${SW_HIDE}
  Call ModelsBuild
  GetDlgItem $0 $HWNDPARENT 1
  EnableWindow $0 1
  GetDlgItem $0 $HWNDPARENT 3
  EnableWindow $0 1
FunctionEnd

; Builds the page body from $ModelsFound ("" = nothing found) and $ModelsDir.
Function ModelsBuild
  ${If} $ModelsFound != ""
    ${NSD_CreateLabel} 0 0 100% 28u "Whisper models were found on this PC. The speech engine is included in this installer, so nothing else needs to be downloaded."
    Pop $0
    nsDialogs::CreateControl BUTTON "${__NSD_FirstRadioButton_STYLE}|0x2000" "${__NSD_FirstRadioButton_EXSTYLE}" 0 32u 100% 22u "Use the models found in $ModelsFound"
    Pop $ModelsRadioFound
    ${NSD_OnClick} $ModelsRadioFound ModelsRadioClick
    nsDialogs::CreateControl BUTTON "${__NSD_AdditionalRadioButton_STYLE}" "${__NSD_AdditionalRadioButton_EXSTYLE}" 0 56u 100% 12u "Download a fresh copy (about 1.6 GB)"
    Pop $ModelsRadioFresh
    ${NSD_OnClick} $ModelsRadioFresh ModelsRadioClick
    ${If} $ModelsDir == $ModelsFound
      ${NSD_Check} $ModelsRadioFound
    ${ElseIf} $ModelsDir == $ModelsDefault
      ${NSD_Check} $ModelsRadioFresh
    ${EndIf}
    ${NSD_CreateLabel} 0 74u 100% 10u "Folder for the speech engine and models:"
    Pop $0
    ${NSD_CreateText} 0 86u 76% 12u "$ModelsDir"
    Pop $ModelsDirText
    ${NSD_CreateBrowseButton} 79% 85u 21% 14u "Browse..."
    Pop $0
    ${NSD_OnClick} $0 ModelsBrowse
    ${NSD_CreateLabel} 0 102u 100% 20u ""
    Pop $ModelsNoteLbl
  ${Else}
    StrCpy $ModelsRadioFound 0
    StrCpy $ModelsRadioFresh 0
    ${NSD_CreateLabel} 0 0 100% 48u "Speech recognition runs on Whisper. The speech engine is included in this installer. Only the Whisper model (about 1.6 GB) is downloaded after the installation, into the folder below. Most people just click Next.$\r$\n$\r$\nAlready have Whisper models (ggml-*.bin)? Choose their folder and they are used where they are."
    Pop $0
    ${NSD_CreateText} 0 56u 76% 12u "$ModelsDir"
    Pop $ModelsDirText
    ${NSD_CreateBrowseButton} 79% 55u 21% 14u "Browse..."
    Pop $0
    ${NSD_OnClick} $0 ModelsBrowse
    ${NSD_CreateLabel} 0 74u 100% 24u ""
    Pop $ModelsNoteLbl
  ${EndIf}
FunctionEnd

Function ModelsRadioClick
  ${NSD_GetState} $ModelsRadioFound $0
  ${If} $0 = ${BST_CHECKED}
    ${NSD_SetText} $ModelsDirText $ModelsFound
    ${NSD_SetText} $ModelsNoteLbl ""
  ${Else}
    ${NSD_SetText} $ModelsDirText $ModelsDefault
    ${NSD_SetText} $ModelsNoteLbl "About 1.6 GB will be downloaded into this folder."
  ${EndIf}
FunctionEnd

Function ModelsBrowse
  ; Starts in the folder where models were found, else at the top ("This PC", all drives).
  nsDialogs::SelectFolderDialog "Choose the folder for the Whisper engine and models" "$ModelsFound"
  Pop $0
  ${If} $0 != error
    ${NSD_SetText} $ModelsDirText $0
    ; A custom folder: neither radio applies any more.
    ${If} $ModelsRadioFound != 0
      ${NSD_Uncheck} $ModelsRadioFound
      ${NSD_Uncheck} $ModelsRadioFresh
    ${EndIf}
    ; The Windows folder dialog cannot be hooked while browsing: checked right after OK. A rough parent folder is
    ; enough, its subfolders are searched; the models folder stays the one picked.
    ${NSD_SetText} $ModelsNoteLbl "Checking this folder..."
    StrCpy $ModelsPick $0
    StrCpy $2 $0 1 -1
    ${If} $2 == "\"
      StrCpy $ModelsPick "$0\"
    ${EndIf}
    StrCpy $FindArgs ' --dir "$ModelsPick"'
    Call FindModels
    ${If} $R2 != ""
      ${NSD_SetText} $ModelsNoteLbl "Found $R1 in $R2. No model download is needed."
    ${ElseIf} $FindOk = 1
      ${NSD_SetText} $ModelsNoteLbl "No Whisper model here: about 1.6 GB will be downloaded into it."
    ${Else}
      ${NSD_SetText} $ModelsNoteLbl ""
    ${EndIf}
  ${EndIf}
FunctionEnd

Function ModelsPageLeave
  ${NSD_GetText} $ModelsDirText $ModelsDir
  ${If} $ModelsRadioFound != 0
    ${NSD_GetState} $ModelsRadioFound $0
    ${NSD_GetState} $ModelsRadioFresh $1
    ${If} $0 = ${BST_CHECKED}
      StrCpy $ModelsDir $ModelsFound
    ${ElseIf} $1 = ${BST_CHECKED}
      StrCpy $ModelsDir $ModelsDefault
    ${EndIf}
  ${EndIf}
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
  ; A failure was already printed by --setup and never fails the install: the app finishes it from its Setup page.
  ${If} $0 != 0
    StrCpy $SetupFailed 1
    DetailPrint "Setup will finish when the app starts. It opens on the Setup page."
  ${EndIf}
!macroend


; Uninstall: the box on the confirm page ("Also remove my history, settings and downloaded models (not a folder you
; chose)", off by default, never set by a silent, passive or update uninstall) makes this move the app's data to the
; RECYCLE BIN, not delete it: the folder `%LOCALAPPDATA%\TrisprFlowLite` (settings.json and history\ first, as their own
; items, so they survive even when the rest is too big for the Bin), its `.backup` sibling and the WebView profile
; folders named after the identifier (the template's own `RmDir /r` for those is removed, see installer.nsi change 4).
; PowerShell with VisualBasic's FileSystem, which is SHFileOperation with FOF_ALLOWUNDO | FOF_NOCONFIRMATION |
; FOF_SILENT: no console (nsExec), no dialog. A folder moves as one item, so a junction inside it stays a link and what
; it points to is never touched (tested 2026-11-27). Windows deletes for good only when the Bin is off for that drive or
; the item is bigger than the Bin; a models folder the user chose lies outside and is never touched. The paths come from
; the environment of the process ($$ is a literal dollar for NSIS): %LOCALAPPDATA% is the user's, as the app uses it.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    nsExec::Exec `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -WindowStyle Hidden -Command "$$o='OnlyErrorDialogs'; $$r='SendToRecycleBin'; Add-Type -AssemblyName Microsoft.VisualBasic; $$fs=[Microsoft.VisualBasic.FileIO.FileSystem]; $$d=$$env:LOCALAPPDATA+'\TrisprFlowLite'; if (Test-Path -LiteralPath ($$d+'\settings.json')) { $$fs::DeleteFile($$d+'\settings.json',$$o,$$r) }; foreach ($$p in ($$d+'\history'),$$d,($$d+'.backup'),($$env:LOCALAPPDATA+'\${BUNDLEID}'),($$env:APPDATA+'\${BUNDLEID}')) { if (Test-Path -LiteralPath $$p) { $$fs::DeleteDirectory($$p,$$o,$$r) } }"`
    Pop $0
  ${EndIf}
!macroend
