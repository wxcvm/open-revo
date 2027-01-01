//! Standalone SCM process. No GUI or command line dispatch.
use openrevo_hardware::{Action, Lane, Reply, MAX_REPLY};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::{
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
    thread::sleep,
    time::{Duration, Instant},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Security::{Authorization::*, SECURITY_ATTRIBUTES},
        Storage::FileSystem::*,
        System::{
            Pipes::*, RemoteDesktop::WTSGetActiveConsoleSessionId, Services::*, Threading::*,
        },
    },
};

#[macro_export]
macro_rules! log_debug { ($target:expr,$($arg:tt)*)=>{let _=format_args!($($arg)*);}; }
#[allow(dead_code)]
#[path = "../../../src/hal/service.rs"]
mod hal;

mod mimo_policy;
mod mimo_native;
mod mimo_service;

static STOP: AtomicBool = AtomicBool::new(false);
static RESTORE_ON_STOP: AtomicBool = AtomicBool::new(false);
unsafe extern "system" fn control(
    code: u32,
    event: u32,
    _: *mut std::ffi::c_void,
    _: *mut std::ffi::c_void,
) -> u32 {
    match code {
        SERVICE_CONTROL_STOP => {
            RESTORE_ON_STOP.store(true, Ordering::Release);
            STOP.store(true, Ordering::Release);
        }
        SERVICE_CONTROL_SHUTDOWN => STOP.store(true, Ordering::Release),
        SERVICE_CONTROL_INTERROGATE => {}
        SERVICE_CONTROL_POWEREVENT => {
            // Resume / power source events only. Worker debounces and independently reads ACLineStatus.
            if matches!(event, 0x0007 | 0x0012) { mimo_service::signal(); }
        }
        _ => return ERROR_CALL_NOT_IMPLEMENTED,
    }
    0
}
struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

// OwnedHandle is thread-transferable and closes the single kernel handle.
// Unlike a raw HANDLE wrapper, moving a server pipe needs no unsafe Send impl.
struct ServerPipe(OwnedHandle);
impl ServerPipe {
    fn raw(&self) -> HANDLE { self.0.as_raw_handle() }
}
fn pipe(name: &str) -> Result<ServerPipe, u32> {
    let wide: Vec<_> = name.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let mut descriptor = null_mut();
        // Interactive tokens can exchange data but not create server instances.
        // Service-account CI workers lack INTERACTIVE. Only test pipes also
        // permit the creating owner, with the exact same data-access mask.
        #[cfg(test)]
        let dacl = w!("D:P(A;;GA;;;SY)(A;;0x00100083;;;IU)(A;;0x00100083;;;OW)");
        #[cfg(not(test))]
        let dacl = w!("D:P(A;;GA;;;SY)(A;;0x00100083;;;IU)");
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            dacl,
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(GetLastError());
        }
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let h = CreateNamedPipeW(
            wide.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            MAX_REPLY as u32,
            512,
            500,
            &sa,
        );
        let error = GetLastError();
        LocalFree(descriptor);
        if h == INVALID_HANDLE_VALUE {
            Err(error)
        } else {
            Ok(ServerPipe(OwnedHandle::from_raw_handle(h)))
        }
    }
}
fn approved_client(h: HANDLE) -> bool {
    unsafe {
        let mut pid = 0;
        let mut session = 0;
        if GetNamedPipeClientSessionId(h, &mut session) == 0
            || session == 0
            || session != WTSGetActiveConsoleSessionId()
            || GetNamedPipeClientProcessId(h, &mut pid) == 0
        {
            return false;
        }
        let p = Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid));
        if p.0.is_null() {
            return false;
        }
        let mut buffer = [0u16; 1024];
        let mut len = buffer.len() as u32;
        if QueryFullProcessImageNameW(p.0, 0, buffer.as_mut_ptr(), &mut len) == 0 {
            return false;
        }
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let expected = exe.with_file_name("open-revo.exe");
        String::from_utf16(&buffer[..len as usize])
            .is_ok_and(|s| s.eq_ignore_ascii_case(&expected.to_string_lossy()))
    }
}
fn read(h: HANDLE, buf: &mut [u8]) -> Option<usize> {
    let end = Instant::now() + Duration::from_secs(2);
    while Instant::now() < end && !STOP.load(Ordering::Acquire) {
        let mut n = 0;
        unsafe {
            if ReadFile(h, buf.as_mut_ptr(), buf.len() as u32, &mut n, null_mut()) != 0 {
                return Some(n as usize);
            }
            if GetLastError() != ERROR_NO_DATA {
                return None;
            }
        }
        sleep(Duration::from_millis(10));
    }
    None
}
fn handle(h: HANDLE, dispatch: impl FnOnce(Action) -> Reply) {
    let mut input = [0; 512];
    let Some(n) = read(h, &mut input) else { return };
    let result = serde_json::from_slice::<Action>(&input[..n])
        .map_err(|_| "请求格式错误".to_owned())
        .and_then(Action::validate)
        .and_then(dispatch);
    let Ok(data) = serde_json::to_vec(&result) else {
        return;
    };
    if data.len() > MAX_REPLY {
        return;
    }
    let mut sent = 0;
    if unsafe { WriteFile(h, data.as_ptr(), data.len() as u32, &mut sent, null_mut()) } != 0
        && sent as usize == data.len()
    {
        // Wait for consumption, never block service shutdown in FlushFileBuffers.
        read(h, &mut [0]);
    }
}
fn connected(h: HANDLE) -> bool {
    unsafe { ConnectNamedPipe(h, null_mut()) != 0 || GetLastError() == ERROR_PIPE_CONNECTED }
}
unsafe extern "system" fn service_main(_: u32, _: *mut *mut u16) {
    let status = RegisterServiceCtrlHandlerExW(w!("OpenRevoHardware"), Some(control), null());
    if status.is_null() {
        return;
    }
    let report = |state, code| {
        let s = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: state,
            dwControlsAccepted: if state == SERVICE_RUNNING {
                SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN | SERVICE_ACCEPT_POWEREVENT
            } else {
                0
            },
            dwWin32ExitCode: code,
            dwWaitHint: if state == SERVICE_STOP_PENDING { 30_000 } else { 0 },
            ..Default::default()
        };
        SetServiceStatus(status, &s)
    };
    // Reserve every protected lane before declaring the service running. A
    // failure closes the already-open instances; never silently use a less
    // protected pipe or allow one task to occupy the entire service.
    let mut channels = Vec::new();
    for lane in Lane::ALL {
        match pipe(lane.name()) {
            Ok(p) => channels.push((lane, p)),
            Err(code) => {
                report(SERVICE_STOPPED, code);
                return;
            }
        }
    }
    let mut workers = Vec::new();
    for (lane, pipe) in channels {
        match std::thread::Builder::new().name(format!("hardware-pipe-{lane:?}"))
            .spawn(move || listen(lane, pipe)) {
            Ok(worker) => workers.push(worker),
            Err(_) => {
                STOP.store(true, Ordering::Release);
                for worker in workers { let _ = worker.join(); }
                report(SERVICE_STOPPED, ERROR_NOT_ENOUGH_MEMORY);
                return;
            }
        }
    }
    let mimo = hal::mimo_board_supported().then(|| std::thread::spawn(|| mimo_service::run(&STOP, &RESTORE_ON_STOP)));
    report(SERVICE_RUNNING, 0);
    while !STOP.load(Ordering::Acquire) { sleep(Duration::from_millis(100)); }
    if let Some(worker) = mimo { workers.push(worker); }
    // Keep the old bounded SCM shutdown contract for all listener/worker
    // threads. The journal still blocks removal on unresolved MIMO ownership.
    report(SERVICE_STOP_PENDING, 0);
    let end = Instant::now() + Duration::from_secs(25);
    while workers.iter().any(|w| !w.is_finished()) && Instant::now() < end {
        sleep(Duration::from_millis(100));
    }
    for worker in workers {
        if worker.is_finished() { let _ = worker.join(); }
    }
    report(SERVICE_STOPPED, 0);
}
fn listen(lane: Lane, pipe: ServerPipe) {
    let h = pipe.raw();
    while !STOP.load(Ordering::Acquire) {
        if connected(h) {
            if approved_client(h) {
                handle(h, |action| dispatch_lane(lane, action));
            }
            unsafe { DisconnectNamedPipe(h); }
        } else {
            if unsafe { GetLastError() } == ERROR_NO_DATA {
                unsafe { DisconnectNamedPipe(h); }
            }
            sleep(Duration::from_millis(50));
        }
    }
}
static FIRMWARE_GATE: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
fn dispatch_lane(lane: Lane, action: Action) -> Reply {
    dispatch_with(lane, action, dispatch)
}
fn dispatch_with(lane: Lane, action: Action, execute: impl FnOnce(Action) -> Reply) -> Reply {
    let action = action.validate()?;
    if !lane.accepts(action) {
        return Err("请求与专用服务通道不匹配（未执行）".into());
    }
    if matches!(action, Action::MimoStatus {} | Action::MimoOptIn { .. } | Action::MimoRetryRestore {}) {
        // NetAdapter policy never holds the firmware lock. Its slow WMI call
        // already runs on an independent worker, not on any IPC listener.
        return execute(action);
    }
    // The physical board operations stay serialized, including the CAS checks
    // and final readback. Telemetry is opportunistic and cannot queue-jump
    // a requested control/battery action. Explicit calls have a bounded wait
    // and get the next fair handoff, not a retry after an unknown write.
    let wait = if matches!(action, Action::Telemetry {}) {
        Duration::from_millis(100)
    } else { Duration::from_secs(8) };
    let guard = FIRMWARE_GATE.try_lock_for(wait)
        .ok_or("固件控制正在处理其他请求（本次未执行，请刷新）")?;
    let result = execute(action);
    parking_lot::MutexGuard::unlock_fair(guard);
    result
}

fn dispatch(action: Action) -> Reply {
    let state = match action {
        Action::MimoStatus {} | Action::MimoOptIn { .. } | Action::MimoRetryRestore {} => {
            if !hal::mimo_board_supported() { return Err("当前主板未启用此服务策略".into()); }
            match action {
                Action::MimoStatus {} => mimo_service::status(),
                Action::MimoOptIn { expected, enabled } => mimo_service::opt_in(expected, enabled),
                Action::MimoRetryRestore {} => mimo_service::retry_restore(),
                _ => unreachable!(),
            }?
        }
        _ => return hal::execute(action),
    };
    Ok(openrevo_hardware::Snapshot { mimo: Some(state), ..Default::default() })
}

fn main() {
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: w!("OpenRevoHardware").cast_mut(),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        std::process::exit(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::{mpsc, atomic::AtomicUsize}, fs::OpenOptions, os::windows::fs::OpenOptionsExt};
    static TEST_PIPE: AtomicUsize = AtomicUsize::new(0);
    fn test_name() -> String {
        format!("{}.test.{}.{}", openrevo_hardware::PIPE, std::process::id(), TEST_PIPE.fetch_add(1, Ordering::Relaxed))
    }
    fn connect_test(server: &ServerPipe) {
        let end = Instant::now() + Duration::from_secs(5);
        while !connected(server.raw()) {
            assert!(Instant::now() < end, "test client did not connect");
            sleep(Duration::from_millis(10));
        }
    }
    fn start_test(name: &str, action: Action) -> std::thread::JoinHandle<Reply> {
        let name = name.to_owned();
        std::thread::spawn(move || {
            let input = serde_json::to_vec(&action).unwrap();
            openrevo_hardware::exchange(&name, std::process::id(), &input)
        })
    }
    fn fake(mode: u8) -> Reply {
        Ok(openrevo_hardware::Snapshot { mode: Some(mode), ..Default::default() })
    }
    #[test]
    fn busy_instance_waits_before_send_and_dispatches_each_request_once() {
        let name = test_name();
        let server = pipe(&name).unwrap();
        let first = start_test(&name, Action::Status {});
        connect_test(&server);
        // Raw Windows busy check: same access mask as the production client.
        let busy = OpenOptions::new().read(true).write(true).access_mode(0x100083)
            .security_qos_flags(SECURITY_SQOS_PRESENT).open(&name).unwrap_err();
        assert_eq!(busy.raw_os_error(), Some(ERROR_PIPE_BUSY as i32));
        let second = start_test(&name, Action::MimoOptIn { expected: false, enabled: true });
        let calls = AtomicUsize::new(0);
        handle(server.raw(), |a| {
            assert_eq!(a, Action::Status {});
            calls.fetch_add(1, Ordering::SeqCst);
            sleep(Duration::from_millis(300));
            fake(2)
        });
        unsafe { DisconnectNamedPipe(server.raw()); }
        connect_test(&server);
        handle(server.raw(), |a| {
            assert_eq!(a, Action::MimoOptIn { expected: false, enabled: true });
            calls.fetch_add(1, Ordering::SeqCst);
            fake(3)
        });
        unsafe { DisconnectNamedPipe(server.raw()); }
        assert_eq!(first.join().unwrap().unwrap().mode, Some(2));
        assert_eq!(second.join().unwrap().unwrap().mode, Some(3));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn disconnected_receipt_is_unknown_and_never_replayed() {
        let name = test_name();
        let server = pipe(&name).unwrap();
        let client = start_test(&name, Action::MimoOptIn { expected: false, enabled: true });
        connect_test(&server);
        let mut input = [0u8; 512];
        let n = read(server.raw(), &mut input).unwrap();
        assert_eq!(serde_json::from_slice::<Action>(&input[..n]).unwrap(),
            Action::MimoOptIn { expected: false, enabled: true });
        unsafe { DisconnectNamedPipe(server.raw()); }
        let err = client.join().unwrap().unwrap_err();
        assert!(err.contains("结果未知"), "{err}");
        let end = Instant::now() + Duration::from_millis(400);
        while Instant::now() < end {
            assert!(!connected(server.raw()), "request was replayed after send");
            sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn separate_connections_progress_while_another_pipe_is_occupied() {
        let busy_name = test_name();
        let free_name = test_name();
        let busy = pipe(&busy_name).unwrap();
        let free = pipe(&free_name).unwrap();
        let first = start_test(&busy_name, Action::Telemetry {});
        connect_test(&busy);
        let second = start_test(&free_name, Action::MimoStatus {});
        connect_test(&free);
        handle(free.raw(), |a| { assert_eq!(a, Action::MimoStatus {}); fake(3) });
        unsafe { DisconnectNamedPipe(free.raw()); }
        assert_eq!(second.join().unwrap().unwrap().mode, Some(3));
        handle(busy.raw(), |a| { assert_eq!(a, Action::Telemetry {}); fake(2) });
        unsafe { DisconnectNamedPipe(busy.raw()); }
        assert_eq!(first.join().unwrap().unwrap().mode, Some(2));
    }

    #[test]
    fn board_gate_is_serial_and_mimo_never_waits_behind_it() {
        let guard = FIRMWARE_GATE.lock();
        let (tx, rx) = mpsc::channel();
        let m = std::thread::spawn(move || {
            tx.send(dispatch_with(Lane::MimoStatus, Action::MimoStatus {}, |_| fake(3))).unwrap();
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap().unwrap().mode, Some(3));
        m.join().unwrap();
        let (tx, rx) = mpsc::channel();
        let t = std::thread::spawn(move || {
            tx.send(dispatch_with(Lane::Telemetry, Action::Telemetry {}, |_| panic!("telemetry entered occupied board gate"))).unwrap();
        });
        let err = rx.recv_timeout(Duration::from_secs(2)).unwrap().unwrap_err();
        assert!(err.contains("未执行"));
        t.join().unwrap();
        let (tx, rx) = mpsc::channel();
        let b = std::thread::spawn(move || {
            tx.send(dispatch_with(Lane::BatteryStatus, Action::ChargeStatus {}, |_| fake(2))).unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        parking_lot::MutexGuard::unlock_fair(guard);
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap().unwrap().mode, Some(2));
        b.join().unwrap();
        assert!(dispatch_with(Lane::MimoStatus, Action::MimoOptIn { expected: false, enabled: true },
            |_| panic!("write accepted on status-only lane")).is_err());
    }

    #[test]
    fn local_pipe_roundtrip_with_zero_hardware_access() {
        let pid = std::process::id();
        let name = format!("{}.test.{pid}", openrevo_hardware::PIPE);
        let server = pipe(&name).unwrap();
        let worker = std::thread::spawn(move || {
            openrevo_hardware::exchange(&name, pid, br#"{"op":"status"}"#)
        });
        let end = Instant::now() + Duration::from_secs(4);
        while !connected(server.raw()) {
            if worker.is_finished() {
                panic!("client: {:?}", worker.join().unwrap());
            }
            assert!(Instant::now() < end, "test client did not connect");
            sleep(Duration::from_millis(20));
        }
        assert!(!approved_client(server.raw()));
        handle(server.raw(), |a| {
            assert_eq!(a, Action::Status {});
            Ok(openrevo_hardware::Snapshot {
                mode: Some(2),
                ..Default::default()
            })
        });
        assert_eq!(worker.join().unwrap().unwrap().mode, Some(2));
    }
}
