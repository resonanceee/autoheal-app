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
  ; Any other process of this install holds its exe and fails the delete below (issue #55: Program Files\Autoheal\
  ; autoheal.exe left after a console `autoheal.exe watch`): end everything run from here or from the service's bin,
  ; and the app's WebView2 processes, so its profile can go too. CIM: the uninstaller is 32-bit, Get-Process paths are not.
  ReadEnvStr $1 PROGRAMDATA
  nsExec::Exec `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command "$$p = @(Get-CimInstance Win32_Process | ? { $$_.ExecutablePath -like '$INSTDIR\*' -or $$_.ExecutablePath -like '$1\Autoheal\bin\*' -or ($$_.Name -eq 'msedgewebview2.exe' -and $$_.CommandLine -like '*\${BUNDLEID}\EBWebView*') }); $$p | % { Stop-Process -Id $$_.ProcessId -Force -EA 0 }; if ($$p) { Wait-Process -Id $$p.ProcessId -Timeout 10 -EA 0 }"`
  Pop $0
  ; Silent and passive uninstalls skip the page: `uninstall.exe /S /DELETEAPPDATA` stands for its ticked checkbox.
  ${GetOptions} $CMDLINE "/DELETEAPPDATA" $0
  ${IfNot} ${Errors}
    StrCpy $DeleteAppDataCheckboxState 1
  ${EndIf}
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
  ${If} $UpdateMode <> 1
    ; A file something else still holds (an antivirus scan, a process the kill above could not end) is not left
    ; behind: retry a moment, then Windows deletes it at the next restart and the user is told. Never on an update,
    ; whose new files would go at the restart too.
    ${For} $2 1 10
      ${IfNot} ${FileExists} "$INSTDIR\autoheal.exe"
      ${AndIfNot} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
        ${Break}
      ${EndIf}
      Sleep 500
      Delete "$INSTDIR\autoheal.exe"
      Delete "$INSTDIR\${MAINBINARYNAME}.exe"
    ${Next}
    Delete /REBOOTOK "$INSTDIR\autoheal.exe"
    Delete /REBOOTOK "$INSTDIR\${MAINBINARYNAME}.exe"
    RMDir /r /REBOOTOK "$1\Autoheal\bin"
    ${If} ${RebootFlag}
      RMDir /REBOOTOK "$INSTDIR"
    ${EndIf}
    ; Not the user's data, so gone on every uninstall: scratch files, the speech model download (60 MB), the
    ; installer's own keys (Tauri drops them only with the checkbox) and Windows' tray records of this exe, where the
    ; app sets IsPromoted (tray_promo.rs). A record's ExecutablePath ends in \Autoheal\autoheal-app.exe (26 chars).
    RMDir /r "$1\Autoheal\tmp"
    RMDir /r "$1\Autoheal\update"
    DeleteRegKey HKLM "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty HKLM "${MANUKEY}"
    DeleteRegValue HKCU "${MANUPRODUCTKEY}" "Installer Language"
    DeleteRegKey /ifempty HKCU "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty HKCU "${MANUKEY}"
    SetShellVarContext current
    RMDir /r "$APPDATA\${BUNDLEID}\models"
    RMDir "$APPDATA\${BUNDLEID}"
    StrCpy $2 0
    ${Do}
      EnumRegKey $3 HKCU "Control Panel\NotifyIconSettings" $2
      ${IfThen} $3 == "" ${|} ${ExitDo} ${|}
      ReadRegStr $4 HKCU "Control Panel\NotifyIconSettings\$3" "ExecutablePath"
      StrCpy $4 $4 "" -26
      ${If} $4 == "\Autoheal\autoheal-app.exe"
        DeleteRegKey HKCU "Control Panel\NotifyIconSettings\$3"
      ${Else}
        IntOp $2 $2 + 1
      ${EndIf}
    ${Loop}
  ${EndIf}
  ; The uninstall page's checkbox (deleteAppData in windows/<Language>.nsh) or /DELETEAPPDATA: also the history, Undo
  ; records, sign-in and settings. Tauri's template has already removed %APPDATA% and %LOCALAPPDATA%\${BUNDLEID}
  ; (the app's settings, WebView2 data). Never on an update.
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    RMDir /r /REBOOTOK "$1\Autoheal"
  ${EndIf}
  ${If} ${RebootFlag}
  ${AndIf} $PassiveMode <> 1
    MessageBox MB_OK|MB_ICONINFORMATION "$(restartToFinish)" /SD IDOK
  ${EndIf}
!macroend
