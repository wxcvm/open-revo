//! The default foreground launch reuses existing hardware or requests Windows UAC.
//! The hardware activation event can only ask this process to show its main window:
//! it accepts no arguments, paths, commands, or hardware writes.
use super::{handoff, win};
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
            LPARAM, WAIT_OBJECT_0,
        },
        System::Threading::{
            CreateEventW, CreateMutexW, GetCurrentProcess, OpenEventW, OpenProcess, SetEvent,
            WaitForMultipleObjects, EVENT_MODIFY_STATE, INFINITE,
            PROCESS_QUERY_LIMITED_INFORMATION,
        },
        UI::WindowsAndMessaging::{
            AllowSetForegroundWindow, EnumWindows, FindWindowW, GetWindowTextW,
            GetWindowThreadProcessId, IsIconic, IsWindowVisible, MessageBoxW, SetForegroundWindow,
            ShowWindowAsync, MB_ICONINFORMATION, MB_OK, SW_RESTORE,
        },
    },
};

struct Listener(Arc<OwnedHandle>);
struct Instance {
    pid: u32,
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
    // Default double-click or an explicit foreground request. Never auto-elevate
    // background launches, the handoff child, or other CLI operations.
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

fn event_name(identifier: &str, pid: u32, created: u64) -> Vec<u16> {
    win::wide(format!(
        r"Local\{identifier}.HardwareView.v1.{pid}.{created}"
    ))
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
            created: win::creation(process)?,
            elevated,
            same_path,
            _process: handle,
        }))
    }
}

fn wake_existing(identifier: &str, instance: &Instance) -> bool {
    let name = event_name(identifier, instance.pid, instance.created);
    unsafe {
        let _ = AllowSetForegroundWindow(instance.pid);
        if instance.same_path {
            for _ in 0..4 {
                if let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) {
                    let _event = OwnedHandle::from_raw_handle(event.0);
                    return SetEvent(event).is_ok();
                }
                // The singleton window is created just before the hardware setup.
                std::thread::sleep(Duration::from_millis(90));
            }
        }
        // Compatibility with the already-running older build. Only bring its
        // verified hardware window forward; do not send privileged IPC.
        let mut query = (instance.pid, HWND::default());
        let _ = EnumWindows(
            Some(find_legacy_panel),
            LPARAM((&mut query as *mut (u32, HWND)) as isize),
        );
        let window = query.1;
        if window.is_invalid() {
            return false;
        }
        if !ShowWindowAsync(window, SW_RESTORE).as_bool() && !IsWindowVisible(window).as_bool() {
            return false;
        }
        let _ = SetForegroundWindow(window);
        for _ in 0..6 {
            if IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(65));
        }
        false
    }
}

unsafe extern "system" fn find_legacy_panel(hwnd: HWND, data: LPARAM) -> BOOL {
    let query = &mut *(data.0 as *mut (u32, HWND));
    let mut pid = 0;
    if GetWindowThreadProcessId(hwnd, Some(&mut pid)) != 0 && pid == query.0 {
        let mut title = [0u16; 64];
        let len = GetWindowTextW(hwnd, &mut title);
        if len > 0 && String::from_utf16_lossy(&title[..len as usize]) == "OpenRevo" {
            query.1 = hwnd;
            return BOOL(0);
        }
    }
    BOOL(1)
}

fn notify(text: &str) {
    let body = win::wide(text);
    let title = win::wide("OpenRevo");
    unsafe {
        MessageBoxW(
            HWND::default(),
            PCWSTR(body.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

fn reuse(identifier: &str, hardware: bool) -> Option<bool> {
    match existing(identifier) {
        Ok(None) => None,
        Ok(Some(instance)) if !instance.elevated => Some(false),
        Ok(Some(instance)) => {
            if hardware {
                if !wake_existing(identifier, &instance) {
                    notify(
                        "硬件会话已经运行。本次未再次请求管理员权限；从其托盘图标打开硬件面板。",
                    );
                }
            } else {
                notify("硬件会话仍在运行。使用独立的标准权限管理中心前，先从 OpenRevo 托盘退出硬件会话。");
            }
            Some(true)
        }
        Err(error) => {
            notify(&error);
            Some(true)
        }
    }
}

/// Returns true when the foreground startup was handled without starting a
/// second manager. The remaining path uses the normal standard-user builder.
pub(crate) fn startup(identifier: &str, background: bool, hardware: bool) -> bool {
    if background {
        return false;
    }
    if let Some(handled) = reuse(identifier, hardware) {
        return handled;
    }
    if !hardware {
        return false;
    }
    // Coalesce simultaneous double-clicks while the system consent dialog is
    // up. This handle reserves only a launch attempt, not admin privileges.
    let name = win::wide(format!(r"Local\{identifier}.HardwareLaunch.v1"));
    let Ok((guard, already)) = (|| unsafe {
        SetLastError(ERROR_SUCCESS);
        let handle = CreateMutexW(None, false, PCWSTR(name.as_ptr()))?;
        let already = GetLastError() == ERROR_ALREADY_EXISTS;
        Ok::<_, windows::core::Error>((OwnedHandle::from_raw_handle(handle.0), already))
    })() else {
        return false;
    };
    if already {
        return true;
    }
    let _guard = guard;
    if let Some(handled) = reuse(identifier, hardware) {
        return handled;
    }
    match handoff::launch(0) {
        Ok(()) => true,
        Err(error) => {
            crate::log_warn!(
                "STARTUP",
                "Hardware request not accepted, opening standard manager: {error}"
            );
            false
        }
    }
}

pub(crate) fn listen(app: &AppHandle) -> win::Outcome<()> {
    let pid = std::process::id();
    let name = event_name(
        &app.config().identifier,
        pid,
        win::creation(unsafe { GetCurrentProcess() })?,
    );
    // The event belongs to the ordinary desktop user, not an elevated command
    // channel. The sole effect of a signal is restoring this app's main window.
    let event = win::as_user(|| unsafe {
        SetLastError(ERROR_SUCCESS);
        let handle = CreateEventW(None, false, false, PCWSTR(name.as_ptr())).map_err(win::error)?;
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        let handle = OwnedHandle::from_raw_handle(handle.0);
        if exists {
            return Err("窗口唤回事件已经存在，未接管。".into());
        }
        Ok(handle)
    })?;
    let stop = unsafe {
        let handle = CreateEventW(None, false, false, PCWSTR::null()).map_err(win::error)?;
        Arc::new(OwnedHandle::from_raw_handle(handle.0))
    };
    let waiter = stop.clone();
    let window = app.clone();
    std::thread::Builder::new()
        .name("openrevo-hardware-view".into())
        .spawn(move || {
            let handles = [
                HANDLE(waiter.as_raw_handle()),
                HANDLE(event.as_raw_handle()),
            ];
            while unsafe { WaitForMultipleObjects(&handles, false, INFINITE) }.0
                == WAIT_OBJECT_0.0 + 1
            {
                request_main_window(&window, MainWindowMode::Preferred);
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
    fn only_default_or_explicit_foreground_requests_elevation() {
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
