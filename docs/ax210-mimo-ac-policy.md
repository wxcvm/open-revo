# AX210 AC-only SMPS policy (candidate)

This is an opt-in, service-backed Windows feature for the existing OpenRevo
P916F-STX / BIOS 1.15 hardware-service gate. No driver installation, power
policy changes, UAC workaround, subprocess, PowerShell, or non-AX210 change.

The verified driver contract for this initial implementation is Intel Wi-Fi 6E
AX210 160MHz, PCI VEN_8086&DEV_2725, official version 24.90.0.3. The candidate
queries the physical adapter and exact MIMOPowerSaveMode property through
Root\StandardCimv2 and requires a single matching adapter and property, an
enabled interface, matching GUID and driver registry entry, and the four enum
values 0/1/2/3 with 3 explicitly labelled No SMPS (or 无 SMPS). Other drivers
fail closed; support may be expanded only after verification.

- Enable the option in **Power and Battery Management**. AC source comes from
  GetSystemPowerStatus (not battery charging state). After a stable three-second
  transition, the service records the prior SMPS value durably before changing
  it. Unknown source is a no-write state when enabled.
- The registry property is documented as REG_SZ. The service performs an exact
  per-instance compare/read/write and calls the documented native adapter
  Restart method once; it independently reads both the CIM property and the
  registry afterward. A genuine change can briefly interrupt Wi-Fi.
- On battery or disabling the option, restore the saved original only when the
  same adapter, driver and value still match the owned override. Existing No SMPS
  is not claimed. External changes are not overwritten. The same power state
  does not cause repetitive restart. Startup/resume and source changes are
  independently reconciled; there is no repeat-on-error write loop.
- An ambiguous or interrupted write retains its journal. Disable then use
  **Retry Restore** after checking the actual connection and value. An installer
  service stop attempts a bounded restoration, and unresolved owned changes
  block service removal. Service shutdown does not restart the interface.

Source references:
- https://learn.microsoft.com/en-us/windows/win32/fwp/wmi/netadaptercimprov/msft-netadapteradvancedpropertysettingdata
- https://learn.microsoft.com/en-us/windows/win32/fwp/wmi/netadaptercimprov/restart-msft-netadapter
- https://learn.microsoft.com/en-us/powershell/module/netadapter/get-netadapteradvancedproperty
- https://learn.microsoft.com/en-us/powershell/module/netadapter/set-netadapteradvancedproperty

## Acceptance on physical Windows

1. With default disabled, verify the initial property remains unchanged in AC,
   on battery, and across reboot.
2. Enable on stable AC after noting current property and driver version; confirm
   exactly one restart and the property readback becomes No SMPS. Check WLAN
   re-association and packet loss independently; readback is not RF validation.
3. Switch to battery, confirm saved original is restored once. Use a controlled
   USB/alternative management connection during the transition.
4. Reconnect AC, suspend/resume, repeat status refresh. Ensure duplicate events
   do not restart the adapter and no other interface is modified.
5. Disable the policy and verify the original value. Test interrupted writes,
   external property edits, disabled adapter and driver changes without retries.
6. Verify update/uninstall restores the original or blocks when restoration is
   not confirmed. Do not claim installation or physical performance without
   executing these steps.

## Service transport contention follow-up

The original 0.10.1 candidate used a single pipe instance for every hardware
request. A client that collided before sending received Windows error 231
(`ERROR_PIPE_BUSY`), although the authenticated service remained running.
The Windows report observed this for both MIMO and battery reads; no policy
write was confirmed and the original registry value remained unchanged.

The service now reserves six fixed channels: legacy/control, full status,
telemetry, battery-only status, MIMO status and MIMO control. Each retains the
same protected DACL, first-instance flag, remote-client rejection, active-user
session and installed-process identity checks. Dedicated routes reject actions
of the wrong type. The original channel remains compatible with its existing
request protocol; the updated client chooses the dedicated route. A new client
requires the matching updated service; no automatic fallback is attempted.

A busy **open** waits up to four seconds through WaitNamedPipeW, with short
bounded retries before sending. The server PID is verified before exactly one
message write. An incomplete send or missing/invalid readback is explicitly an
unknown result, never replayed automatically. The board's CAS sequences remain
serialized with a fair handoff; telemetry can wait at most 100 ms for the board
gate and explicit operations at most eight seconds. The battery-only query
does not collect unrelated WMI mode/fan samples. MIMO status is a memory-only
snapshot and NetAdapter reconciliation runs off the IPC and board lanes. The
desktop cache no longer holds a lock during unrelated roundtrips.

Non-destructive tests on Windows: run `cargo test --locked --manifest-path
src-tauri/Cargo.toml -p openrevo-hardware`. Tests create uniquely named local
test pipes, use fake dispatch closures (no physical hardware), check real 231
contention, separate channel progression, exactly-once dispatch, unknown
disconnection, and the serialized board gate. Cross-compiling these tests
checks types but is not a substitute for executing them on Windows.
