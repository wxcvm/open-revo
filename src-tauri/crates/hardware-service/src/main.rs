//! Standalone SCM process. No GUI or command line dispatch.
use openrevo_hardware::{Action, Reply, MAX_REPLY, PIPE};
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

fn pipe(name: &str) -> Result<Handle, u32> {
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
            Ok(Handle(h))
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
    let pipe = match pipe(PIPE) {
        Ok(p) => p,
        Err(code) => {
            report(SERVICE_STOPPED, code);
            return;
        }
    };
    report(SERVICE_RUNNING, 0);
    let mimo = hal::mimo_board_supported().then(|| std::thread::spawn(|| mimo_service::run(&STOP, &RESTORE_ON_STOP)));
    while !STOP.load(Ordering::Acquire) {
        if connected(pipe.0) {
            if approved_client(pipe.0) {
                handle(pipe.0, dispatch)
            }
            DisconnectNamedPipe(pipe.0);
        } else {
            if GetLastError() == ERROR_NO_DATA {
                DisconnectNamedPipe(pipe.0);
            }
            sleep(Duration::from_millis(180));
        }
    }
    drop(pipe);
    if let Some(worker) = mimo {
        // Keep SCM informed and bound the service shutdown wait. The durable
        // journal survives termination and the installer checks it before removal.
        report(SERVICE_STOP_PENDING, 0);
        let end = Instant::now() + Duration::from_secs(25);
        while !worker.is_finished() && Instant::now() < end {
            sleep(Duration::from_millis(100));
        }
        if worker.is_finished() { let _ = worker.join(); }
    }
    report(SERVICE_STOPPED, 0);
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
    #[test]
    fn local_pipe_roundtrip_with_zero_hardware_access() {
        let pid = std::process::id();
        let name = format!("{}.test.{pid}", PIPE);
        let server = pipe(&name).unwrap();
        let worker = std::thread::spawn(move || {
            openrevo_hardware::exchange(&name, pid, br#"{"op":"status"}"#)
        });
        let end = Instant::now() + Duration::from_secs(4);
        while !connected(server.0) {
            if worker.is_finished() {
                panic!("client: {:?}", worker.join().unwrap());
            }
            assert!(Instant::now() < end, "test client did not connect");
            sleep(Duration::from_millis(20));
        }
        assert!(!approved_client(server.0));
        handle(server.0, |a| {
            assert_eq!(a, Action::Status {});
            Ok(openrevo_hardware::Snapshot {
                mode: Some(2),
                ..Default::default()
            })
        });
        assert_eq!(worker.join().unwrap().unwrap().mode, Some(2));
    }
}
