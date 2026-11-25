; Uninstall: the box on the confirm page ("Also remove my history, vocabulary, settings and models", off by
; default, never set by a silent or passive uninstall) already makes Tauri remove the folders named after the
; identifier (WebView profile; Tauri's template uses RmDir /r there, a link in that folder is unlikely). This adds the
; app's own data folder, which has another name.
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
