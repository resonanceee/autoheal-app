; Autoheal hooks for Tauri's NSIS installer (tauri.installer.conf.json). The service exe ships as $INSTDIR\autoheal.exe;
; `service install` copies it into the protected C:\ProgramData\Autoheal\bin, locks down that folder's ACL and
; (re)starts the LocalSystem service, so a fresh install and an upgrade take the same path.

; Closing the tray app only hides it, and the template's Restart Manager check failed to close it in testing (the
; silent upgrade aborted), so end it first. It keeps no state: runs live in the service.
!macro NSIS_HOOK_PREINSTALL
  nsExec::Exec '"$SYSDIR\taskkill.exe" /F /IM autoheal-app.exe'
  Pop $0
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ReadEnvStr $1 PROGRAMDATA
  nsExec::ExecToLog '"$INSTDIR\autoheal.exe" service install'
  Pop $0
  ${If} $0 != 0
    Abort "$(serviceFailed)" ; per language: windows/<Language>.nsh
  ${EndIf}
  ; First install (no saved driver yet), while the network still works: save the WiFi driver. Not fatal.
  ${IfNot} ${FileExists} "$1\Autoheal\drivers\*.*"
    nsExec::ExecToLog '"$INSTDIR\autoheal.exe" vault-drivers --local'
    Pop $0
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ; Stops and deletes the service (its pipe goes with its process) and any leftover helper task.
  nsExec::ExecToLog '"$INSTDIR\autoheal.exe" service uninstall'
  Pop $0
  nsExec::Exec '"$SYSDIR\taskkill.exe" /F /IM autoheal-app.exe'
  Pop $0
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ReadEnvStr $1 PROGRAMDATA
  ; The stopped service's process can hold its exe for a moment.
  ${For} $2 1 10
    RMDir /r "$1\Autoheal\bin"
    ${IfNot} ${FileExists} "$1\Autoheal\bin\*.*"
      ${Break}
    ${EndIf}
    Sleep 500
  ${Next}
  ; The uninstall page's checkbox (deleteAppData in windows/<Language>.nsh). Never on an update.
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    RMDir /r "$1\Autoheal"
  ${EndIf}
!macroend
