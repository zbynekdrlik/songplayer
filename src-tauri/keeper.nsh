; #414: sp-keeper.exe starts MediaPlayer again after an unplanned end, so it
; is ended before the installer or the uninstaller ends MediaPlayer: Tauri's
; template runs both hooks before its own check for a running app. nsExec
; opens no window; "no such process" is fine.
!macro NSIS_HOOK_PREINSTALL
  nsExec::Exec '"$SYSDIR\taskkill.exe" /F /IM sp-keeper.exe'
  Pop $R0
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::Exec '"$SYSDIR\taskkill.exe" /F /IM sp-keeper.exe'
  Pop $R0
!macroend
