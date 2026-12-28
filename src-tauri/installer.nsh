; rclone may still be reading a cloud account. Windows cannot replace or remove a program that is running.
!macro NSIS_HOOK_PREINSTALL
  nsis_tauri_utils::KillProcessCurrentUser "disk-space-monitor-rclone.exe"
  Pop $R0
  Sleep 500
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsis_tauri_utils::KillProcessCurrentUser "disk-space-monitor-rclone.exe"
  Pop $R0
  Sleep 500
!macroend

; What the settings put in the menu of File Explorer. Not when only a newer version comes.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    DeleteRegKey HKCU "Software\Classes\Directory\shell\DiskSpaceMonitor"
    DeleteRegKey HKCU "Software\Classes\Drive\shell\DiskSpaceMonitor"
  ${EndIf}
!macroend
