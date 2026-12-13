; Service registration is confined to the protected all-users installation.
!include "LogicLib.nsh"
!macro CheckProtectedDirectory
  ${If} $INSTDIR != "$PROGRAMFILES64\OpenRevo"
    Abort "OpenRevo Hardware requires the default Program Files directory."
  ${EndIf}
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR") i.r0'
  ${If} $0 != -1
    IntOp $0 $0 & 0x400
    ${If} $0 != 0
      Abort "OpenRevo cannot install a service through a directory link."
    ${EndIf}
  ${EndIf}
!macroend

!macro RemoveHardwareService
  nsExec::ExecToStack '"$SYSDIR\sc.exe" query OpenRevoHardware'
  Pop $0
  Pop $1
  ${If} $0 == 0
    nsExec::ExecToStack '"$SYSDIR\sc.exe" stop OpenRevoHardware'
    Pop $0
    Pop $1
    ${If} $0 != 0
    ${AndIf} $0 != 1062
      Abort "Cannot stop OpenRevoHardware: $0"
    ${EndIf}
    nsExec::ExecToStack '"$SYSDIR\sc.exe" delete OpenRevoHardware'
    Pop $0
    Pop $1
    ${If} $0 != 0
      Abort "Cannot remove OpenRevoHardware: $0"
    ${EndIf}
    StrCpy $2 160
    ${Do}
      Sleep 200
      nsExec::ExecToStack '"$SYSDIR\sc.exe" query OpenRevoHardware'
      Pop $0
      Pop $1
      ${If} $0 == 1060
        ${ExitDo}
      ${EndIf}
      IntOp $2 $2 - 1
      ${If} $2 == 0
        Abort "Service removal pending. Close Services and retry installation."
      ${EndIf}
    ${Loop}
  ${ElseIf} $0 != 1060
    Abort "Cannot inspect OpenRevoHardware: $0"
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro CheckProtectedDirectory
  !insertmacro RemoveHardwareService
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro CheckProtectedDirectory
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\openrevo-hardware.exe") i.r0'
  IntOp $0 $0 & 0x410
  ${If} $0 != 0
    Abort "Hardware service file missing or linked."
  ${EndIf}
  nsExec::ExecToStack '"$SYSDIR\sc.exe" create OpenRevoHardware type= own start= auto binPath= "\"$INSTDIR\openrevo-hardware.exe\"" DisplayName= "OpenRevo Hardware"'
  Pop $0
  Pop $1
  ${If} $0 != 0
    Abort "Cannot register OpenRevoHardware: $0"
  ${EndIf}
  nsExec::ExecToStack '"$SYSDIR\sc.exe" start OpenRevoHardware'
  Pop $0
  Pop $1
  ${If} $0 != 0
    nsExec::Exec '"$SYSDIR\sc.exe" delete OpenRevoHardware'
    Pop $1
    Abort "Cannot start OpenRevoHardware: $0"
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro RemoveHardwareService
!macroend
