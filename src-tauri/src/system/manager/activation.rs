//! Ordinary startup may restore an existing window, but never requests UAC.
//! The hardware activation event can only ask this process to show its main window:
//! it accepts no arguments, paths, commands, or hardware writes.
use super::{win, Landing};
use crate::system::window::{request_main_window, MainWindowMode};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    sync::Arc,
    time::Duration,
};
use tauri::{AppHandle, Manager};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{
            GetLastError, SetLastError, BOOL, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, HANDLE, HWND,
            LPARAM, WAIT_OBJECT_0, WPARAM,
        },
        System::Threading::{
            CreateEventW, GetCurrentProcess, OpenEventW, OpenProcess, SetEvent,
            WaitForMultipleObjects, EVENT_MODIFY_STATE, INFINITE,
            PROCESS_QUERY_LIMITED_INFORMATION,
        },
        UI::WindowsAndMessaging::{
            AllowSetForegroundWindow, EnumWindows, FindWindowW, GetWindowTextW,
            GetWindowThreadProcessId, IsIconic, IsWindowVisible, SendMessageTimeoutW,
            SetForegroundWindow, ShowWindowAsync, SMTO_ABORTIFHUNG, SMTO_BLOCK, SW_RESTORE, WM_NULL,
        },
    },
};

struct Listener(Arc<OwnedHandle>);
struct Instance {
    pid: u32,
    window: HWND,
    created: u64,
    elevated: bool,
    same_path: bool,
    // Keep the specific process object alive during a wake request.
    _process: OwnedHandle,
}

pub(crate) fn wants_hardware<I>(mut args: I) -> bool
where
    I: Iterator,
    I::Item: AsRef<std::ffi::OsStr>,
{
    // Legacy foreground flags only affect which *already running* window is restored.
    match args.next() {
        None => true,
        Some(arg) => {
            ["--hardware", "--visible", "--show"]
                .iter()
                .any(|flag| arg.as_ref().eq_ignore_ascii_case(flag))
                && args.next().is_none()
        }
    }
}

fn event_name(identifier: &str, pid: u32, created: u64, landing: Landing) -> Vec<u16> {
    let event = if landing == Landing::Management { "ShowManagement" } else { "ShowWindow" };
    win::wide(format!(r"Local\{identifier}.{event}.v2.{pid}.{created}"))
}

fn rollback_image(image: &Path, current: &Path) -> bool {
    // During overwrite Windows can move the mapped image from app to its
    // sibling rollback directory. Restrict this case to a native window show.
    let Some(app) = current.parent() else {
        return false;
    };
    let Some(root) = app.parent() else {
        return false;
    };
    if !app
        .file_name()
        .is_some_and(|v| v.eq_ignore_ascii_case("app"))
        || !current
            .file_name()
            .is_some_and(|v| v.eq_ignore_ascii_case("open-revo.exe"))
        || !image.parent().is_some_and(|v| {
            v.as_os_str()
                .eq_ignore_ascii_case(root.join("rollback").as_os_str())
        })
    {
        return false;
    }
    let Some(file) = image.file_name().and_then(|v| v.to_str()) else {
        return false;
    };
    let Some((old, rest)) = file
        .strip_prefix("open-revo-")
        .and_then(|s| s.strip_suffix(".exe"))
        .and_then(|s| s.split_once("-before-"))
    else {
        return false;
    };
    let mut parts = rest.split('-');
    let (Some(next), Some(date), Some(time)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    old.len() == 7
        && old.bytes().all(|x| x.is_ascii_hexdigit())
        && next.len() == 7
        && next.bytes().all(|x| x.is_ascii_hexdigit())
        && date.len() == 8
        && date.bytes().all(|x| x.is_ascii_digit())
        && time.len() == 6
        && time.bytes().all(|x| x.is_ascii_digit())
        && parts.next().is_none()
}

fn existing(identifier: &str) -> win::Outcome<Option<Instance>> {
    // Match the existing Tauri Windows singleton; do not send WM_COPYDATA from
    // the standard token to the elevated process.
    let class = win::wide(format!("{identifier}-sic"));
    let title = win::wide(format!("{identifier}-siw"));
    unsafe {
        let Ok(window) = FindWindowW(PCWSTR(class.as_ptr()), PCWSTR(title.as_ptr())) else {
            return Ok(None);
        };
        let mut pid = 0;
        if GetWindowThreadProcessId(window, Some(&mut pid)) == 0 || pid == 0 {
            return Ok(None);
        }
        let process =
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).map_err(win::error)?;
        let handle = OwnedHandle::from_raw_handle(process.0);
        win::same_desktop_process(process)?;
        let image = win::process_image(process).ok_or("无法读取运行中的 OpenRevo 路径。")?;
        let our_image =
            win::process_image(GetCurrentProcess()).ok_or("无法读取 OpenRevo 启动路径。")?;
        let elevated = win::process_is_elevated(process)?;
        let same_path = image
            .as_os_str()
            .eq_ignore_ascii_case(our_image.as_os_str());
        if !(same_path
            || elevated && rollback_image(&image, &our_image) && win::checked_path(&image).is_ok())
        {
            return Err("另一路径的 OpenRevo 正在运行，请从它的托盘图标打开或退出。".into());
        }
        Ok(Some(Instance {
            pid,
            window,
            created: win::creation(process)?,
            elevated,
            same_path,
            _process: handle,
        }))
    }
}

// A successful event signal is not proof that the receiving UI is responding.
fn responsive(window: HWND) -> bool {
    unsafe {
        SendMessageTimeoutW(
            window, WM_NULL, WPARAM(0), LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK, 250, None,
        ).0 != 0
    }
}

struct PanelQuery {
    pid: u32,
    window: HWND,
    title: &'static str,
}

fn panel(pid: u32, title: &'static str) -> HWND {
    let mut query = PanelQuery { pid, window: HWND::default(), title };
    unsafe {
        let _ = EnumWindows(
            Some(find_legacy_panel),
            LPARAM((&mut query as *mut PanelQuery) as isize),
        );
    }
    query.window
}

fn wake_existing(identifier: &str, instance: &Instance, title: &'static str, landing: Landing) -> bool {
    if !responsive(instance.window) {
        return false;
    }
    let name = event_name(identifier, instance.pid, instance.created, landing);
    unsafe {
        let _ = AllowSetForegroundWindow(instance.pid);
        let signal_sent = instance.same_path
            && OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr()))
                .map(|event| {
                    let _event = OwnedHandle::from_raw_handle(event.0);
                    SetEvent(event).is_ok()
                })
                .unwrap_or(false);
        if !signal_sent {
            // Compatibility with the already-running older build. This only
            // restores a window of the verified process, without privileged IPC.
            let window = panel(instance.pid, title);
            if window.is_invalid() || !responsive(window) {
                return false;
            }
            let _ = ShowWindowAsync(window, SW_RESTORE);
            let _ = SetForegroundWindow(window);
        }
        for _ in 0..20 {
            let window = panel(instance.pid, title);
            if !window.is_invalid() && IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() {
                return responsive(window);
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        false
    }
}

unsafe extern "system" fn find_legacy_panel(hwnd: HWND, data: LPARAM) -> BOOL {
    let query = &mut *(data.0 as *mut PanelQuery);
    let mut pid = 0;
    if GetWindowThreadProcessId(hwnd, Some(&mut pid)) != 0 && pid == query.pid {
        let mut title = [0u16; 64];
        let len = GetWindowTextW(hwnd, &mut title);
        if len > 0 && String::from_utf16_lossy(&title[..len as usize]) == query.title {
            query.window = hwnd;
            return BOOL(0);
        }
    }
    BOOL(1)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Startup {
    Standard,
    Handled,
    Recovery(String),
}

pub(crate) fn startup(identifier: &str, background: bool, reuse_hardware: bool, landing: Landing) -> Startup {
    let instance = match existing(identifier) {
        Ok(None) => return Startup::Standard,
        _ if background => return Startup::Handled,
        Ok(Some(instance)) => instance,
        Err(error) => return Startup::Recovery(error),
    };
    if !instance.elevated && wake_existing(identifier, &instance, "OpenRevo 管理中心", landing) {
        return Startup::Handled;
    }
    if instance.elevated && reuse_hardware && wake_existing(identifier, &instance, "OpenRevo", Landing::Hardware) {
        return Startup::Handled;
    }
    Startup::Recovery(if instance.elevated && !reuse_hardware {
        format!("已有管理员硬件会话（PID {}）。退出该会话后可进入完整的标准权限管理中心。", instance.pid)
    } else {
        format!("现有 OpenRevo 会话（PID {}）未能打开窗口。", instance.pid)
    })
}

// Used only by the visible manager button. Never prompt for a second elevated
// session when the existing owner cannot be safely reused.
pub(super) fn hardware_already_running(identifier: &str) -> win::Outcome<bool> {
    match existing(identifier)? {
        Some(instance) if instance.elevated => {
            if wake_existing(identifier, &instance, "OpenRevo", Landing::Hardware) {
                Ok(true)
            } else {
                Err(format!("硬件窗口未响应（PID {}）。退出该会话后再打开硬件面板。", instance.pid))
            }
        }
        _ => Ok(false),
    }
}

pub(crate) fn show_recovery_if_running(identifier: &str) -> bool {
    match existing(identifier) {
        Ok(None) => false,
        Ok(Some(instance)) if !instance.elevated => {
            let _ = wake_existing(identifier, &instance, "OpenRevo 恢复中心", Landing::Hardware);
            true
        }
        _ => true,
    }
}

pub(crate) fn listen(app: &AppHandle, hardware: bool) -> win::Outcome<()> {
    let pid = std::process::id();
    let identifier = &app.config().identifier;
    let created = win::creation(unsafe { GetCurrentProcess() })?;
    // Neither event carries parameters or permits hardware writes.
    let create_event = |landing| unsafe {
        let name = event_name(identifier, pid, created, landing);
        SetLastError(ERROR_SUCCESS);
        let handle = CreateEventW(None, false, false, PCWSTR(name.as_ptr())).map_err(win::error)?;
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        let handle = OwnedHandle::from_raw_handle(handle.0);
        if exists {
            return Err("窗口唤回事件已经存在，未接管。".into());
        }
        Ok(handle)
    };
    let event = if hardware {
        win::as_user(|| create_event(Landing::Hardware))?
    } else {
        create_event(Landing::Hardware)?
    };
    let management = if hardware { None } else { Some(create_event(Landing::Management)?) };
    let stop = unsafe {
        let handle = CreateEventW(None, false, false, PCWSTR::null()).map_err(win::error)?;
        Arc::new(OwnedHandle::from_raw_handle(handle.0))
    };
    let waiter = stop.clone();
    let window = app.clone();
    std::thread::Builder::new()
        .name("openrevo-window-activation".into())
        .spawn(move || {
            let mut handles = vec![HANDLE(waiter.as_raw_handle()), HANDLE(event.as_raw_handle())];
            if let Some(ref management) = management {
                handles.push(HANDLE(management.as_raw_handle()));
            }
            loop {
                match unsafe { WaitForMultipleObjects(&handles, false, INFINITE) }.0 {
                    result if result == WAIT_OBJECT_0.0 + 1 && hardware =>
                        request_main_window(&window, MainWindowMode::Preferred),
                    result if result == WAIT_OBJECT_0.0 + 1 =>
                        crate::system::desktop_session::request_manager(&window),
                    result if result == WAIT_OBJECT_0.0 + 2 && !hardware =>
                        crate::system::desktop_session::request_management(&window),
                    _ => break,
                }
            }
        })
        .map_err(win::error)?;
    app.manage(Listener(stop));
    Ok(())
}

pub(crate) fn stop(app: &AppHandle) {
    if let Some(listener) = app.try_state::<Listener>() {
        let _ = unsafe { SetEvent(HANDLE(listener.0.as_raw_handle())) };
    }
}

#[cfg(test)]
mod tests {
    use super::{rollback_image, wants_hardware};
    use std::path::Path;

    #[test]
    fn only_default_or_explicit_foreground_can_restore_existing_hardware() {
        assert!(wants_hardware(std::iter::empty::<&str>()));
        assert!(wants_hardware(["--hardware"].into_iter()));
        assert!(wants_hardware(["--visible"].into_iter()));
        for args in [
            vec!["--management"],
            vec!["--minimized"],
            vec!["--hardware", "--minimized"],
            vec!["--openrevo-hardware-handoff", "123", "456"],
        ] {
            assert!(!wants_hardware(args.into_iter()));
        }
    }

    #[test]
    fn hung_window_probe_has_a_deadline() {
        use windows::{
            core::{w, PCWSTR},
            Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP,
            },
        };
        let (ready, window) = std::sync::mpsc::sync_channel(0);
        let (stop, wait) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || unsafe {
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(), w!("STATIC"), PCWSTR::null(), WS_POPUP,
                0, 0, 1, 1, None, None, None, None,
            ).unwrap();
            ready.send(hwnd.0 as usize).unwrap();
            // Intentionally do not pump this thread's messages.
            let _ = wait.recv_timeout(std::time::Duration::from_secs(5));
            let _ = DestroyWindow(hwnd);
        });
        let hwnd = window.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
        let start = std::time::Instant::now();
        assert!(!super::responsive(windows::Win32::Foundation::HWND(hwnd as _)));
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
        let _ = stop.send(());
        worker.join().unwrap();
    }

    #[test]
    fn only_a_related_deployer_rollback_gets_legacy_window_restore() {
        let current = Path::new(r"D:\Demo\app\open-revo.exe");
        assert!(rollback_image(
            Path::new(r"D:\Demo\rollback\open-revo-eb3a852-before-c040162-20261201-124156.exe"),
            current
        ));
        assert!(!rollback_image(
            Path::new(r"D:\Other\rollback\open-revo-eb3a852-before-c040162-20261201-124156.exe"),
            current
        ));
        assert!(!rollback_image(
            Path::new(r"D:\Demo\rollback\open-revo-custom.exe"),
            current
        ));
    }
}
