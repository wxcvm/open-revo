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
    ; Wait for SCM state 1 (STOPPED), avoiding locale-dependent sc output.
    System::Call 'advapi32::OpenSCManagerW(p 0, p 0, i 1) p.r4'
    ${If} $4 == 0
      Abort "Cannot connect to service manager."
    ${EndIf}
    System::Call 'advapi32::OpenServiceW(p r4, w "OpenRevoHardware", i 4) p.r5'
    ${If} $5 == 0
      System::Call 'advapi32::CloseServiceHandle(p r4)'
      Abort "Cannot inspect OpenRevoHardware state."
    ${EndIf}
    System::Alloc 28
    Pop $6
    StrCpy $2 160
    StrCpy $8 0
    ${Do}
      System::Call 'advapi32::QueryServiceStatus(p r5, p r6) i.r7'
      ${If} $7 == 0
        ${ExitDo}
      ${EndIf}
      System::Call '*$6(i, i.r8)'
      ${If} $8 == 1
        ${ExitDo}
      ${EndIf}
      Sleep 200
      IntOp $2 $2 - 1
      ${If} $2 == 0
        ${ExitDo}
      ${EndIf}
    ${Loop}
    System::Free $6
    System::Call 'advapi32::CloseServiceHandle(p r5)'
    System::Call 'advapi32::CloseServiceHandle(p r4)'
    ${If} $8 != 1
      Abort "Service stop pending. Retry installation after OpenRevoHardware stops."
    ${EndIf}
    ; Service clears the durable journal after verified restoration.
    SetRegView 64
    ReadRegStr $3 HKLM "SOFTWARE\OpenRevo\Ax210MimoPolicy" "Journal"
    ${If} $3 != ""
    ${AndIf} $3 != "null"
      nsExec::Exec '"$SYSDIR\sc.exe" start OpenRevoHardware'
      Pop $0
      Abort "AX210 restore unresolved. Disable the MIMO policy and verify restoration before retrying."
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
