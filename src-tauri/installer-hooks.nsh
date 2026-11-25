; Uninstall: the box on the confirm page ("Also remove my history, vocabulary, settings and models", off by
; default, never set by a silent or passive uninstall) already makes Tauri remove the folders named after the
; identifier (WebView profile). This adds the app's own data folder, which has another name.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    SetShellVarContext current
    RmDir /r "$LOCALAPPDATA\TrisprFlowLite"
  ${EndIf}
!macroend
