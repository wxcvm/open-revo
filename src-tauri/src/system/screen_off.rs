//! On Modern Standby, SC_MONITORPOWER may initiate disconnected sleep, not
//! just turn off the panel. Use a bounded, reversible black cover instead.
use super::background_awake::{self, SleepCapabilities};
use std::cell::RefCell;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, WebviewWindow};
use windows::{
    core::w,
    Win32::{
        Foundation::{HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM},
        Graphics::Gdi::{GetStockObject, BLACK_BRUSH, HBRUSH},
        System::{
            LibraryLoader::GetModuleHandleW,
            Power::{PowerClearRequest, PowerRequestDisplayRequired, PowerSetRequest},
        },
        UI::{Input::KeyboardAndMouse::VK_ESCAPE, WindowsAndMessaging::*},
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ScreenOffMode {
    Blank,
    MonitorPowerOff,
}

fn choose_mode(caps: Option<SleepCapabilities>) -> ScreenOffMode {
    match caps {
        Some(SleepCapabilities {
            modern: false,
            classic_s3: true,
        }) => ScreenOffMode::MonitorPowerOff,
        _ => ScreenOffMode::Blank,
    }
}

#[tauri::command]
pub(crate) fn get_screen_off_mode() -> ScreenOffMode {
    choose_mode(background_awake::sleep_capabilities())
}

#[tauri::command]
pub(crate) async fn turn_off_screen(window: WebviewWindow) -> Result<(), String> {
    if window.label() != "main" {
        super::manager::authorize_tools(&window)?;
    }
    request(window.app_handle()).await
}

pub(super) fn request_from_shell(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = request(&app).await {
            crate::log_warn!("SCREEN", "{error}");
        }
    });
}

async fn request(app: &AppHandle) -> Result<(), String> {
    let (send, read) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let _ = send.send(match get_screen_off_mode() {
            ScreenOffMode::Blank => toggle_blank(),
            ScreenOffMode::MonitorPowerOff => power_off_classic_monitor(),
        });
    })
    .map_err(|error| format!("无法提交屏幕操作：{error}"))?;
    read.await.map_err(|_| "屏幕操作未完成".to_owned())?
}

fn power_off_classic_monitor() -> Result<(), String> {
    // No desktop fallback or broadcast. This function is reachable only for
    // positively identified S3 hardware and does not create a power request.
    let hwnd =
        super::power_listener::get_power_watcher_hwnd().ok_or("屏幕控制尚未就绪，请稍后重试。")?;
    unsafe {
        PostMessageW(
            hwnd,
            WM_SYSCOMMAND,
            WPARAM(SC_MONITORPOWER as usize),
            LPARAM(2),
        )
        .map_err(|error| format!("无法关闭显示器：{error}"))
    }
}

const TIMER_ID: usize = 1;
const POLL_MS: u32 = 125;
const GRACE: Duration = Duration::from_millis(350);
static DISMISS_EPOCH: AtomicU64 = AtomicU64::new(0);
static CLASS_READY: OnceLock<bool> = OnceLock::new();

thread_local! {
    // All window operations and drops happen on the thread that owns the HWND.
    static BLANK: RefCell<Option<Blank>> = const { RefCell::new(None) };
}

struct DisplayHold(OwnedHandle);

impl DisplayHold {
    fn start() -> Result<Self, String> {
        let start = || -> windows::core::Result<Self> {
            let owned = background_awake::create_request("OpenRevo Temporary Black Screen")?;
            unsafe { PowerSetRequest(HANDLE(owned.as_raw_handle()), PowerRequestDisplayRequired)? };
            Ok(Self(owned))
        };
        start().map_err(|error| format!("Windows 未接受临时屏幕保活请求，未进入黑屏：{error}"))
    }
}

impl Drop for DisplayHold {
    fn drop(&mut self) {
        // Explicit sleep may already have cleared it. Closing the handle also
        // releases it, including on process exit without a window callback.
        let _ = unsafe {
            PowerClearRequest(HANDLE(self.0.as_raw_handle()), PowerRequestDisplayRequired)
        };
    }
}

struct Blank {
    hwnd: HWND,
    dismiss_epoch: u64,
    armed_at: Instant,
    resize_pending: bool,
    click_started: bool,
    _display_hold: Option<DisplayHold>,
}

impl Blank {
    fn dismiss_reason(&self, epoch: u64, awake_active: Option<bool>) -> Option<&'static str> {
        if self.dismiss_epoch != epoch {
            Some("session lock, suspend or resume")
        } else if self._display_hold.is_some() && awake_active == Some(false) {
            Some("background awake ended")
        } else {
            None
        }
    }

    fn input_armed(&self, now: Instant) -> bool {
        now >= self.armed_at
    }
}

fn finish_blank(hwnd: HWND, reason: &str) {
    crate::log_info!("SCREEN", "Black screen dismissed: {reason}");
    let _ = unsafe { DestroyWindow(hwnd) };
}

fn virtual_bounds() -> Option<(i32, i32, i32, i32)> {
    let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    (width > 0 && height > 0).then(|| {
        (
            unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) },
            unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) },
            width,
            height,
        )
    })
}

pub(super) fn dismiss_blank() {
    // A lock, suspend or resume may arrive on the power-watcher thread. The
    // owner closes the cover and its request on the next tick.
    DISMISS_EPOCH.fetch_add(1, Ordering::Relaxed);
}

unsafe extern "system" fn blank_proc(hwnd: HWND, msg: u32, key: WPARAM, data: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER if key.0 == TIMER_ID => {
            let (reason, resize) = BLANK.with_borrow_mut(|state| {
                state
                    .as_mut()
                    .filter(|blank| blank.hwnd == hwnd)
                    .map_or((None, false), |blank| {
                        let active = if blank._display_hold.is_some() {
                            background_awake::try_active().ok()
                        } else {
                            None
                        };
                        (
                            blank.dismiss_reason(DISMISS_EPOCH.load(Ordering::Relaxed), active),
                            std::mem::take(&mut blank.resize_pending),
                        )
                    })
            });
            if let Some(reason) = reason {
                finish_blank(hwnd, reason);
            } else if resize {
                // Display/DPI notifications can arrive after the cover opens.
                // Treat them as layout changes, not as a request to reveal the desktop.
                if let Some((x, y, width, height)) = virtual_bounds() {
                    let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, width, height, SWP_NOACTIVATE);
                }
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            BLANK.with_borrow_mut(|state| {
                if let Some(blank) = state.as_mut().filter(|blank| blank.hwnd == hwnd) {
                    blank.resize_pending = true;
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            BLANK.with_borrow_mut(|state| {
                if let Some(blank) = state.as_mut().filter(|blank| blank.hwnd == hwnd) {
                    blank.click_started = blank.input_armed(Instant::now());
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if BLANK.with_borrow_mut(|state| {
                state.as_mut().is_some_and(|blank| {
                    blank.hwnd == hwnd && std::mem::take(&mut blank.click_started)
                })
            }) {
                finish_blank(hwnd, "mouse click");
            }
            LRESULT(0)
        }
        WM_KEYDOWN if key.0 == VK_ESCAPE.0 as usize => {
            if BLANK.with_borrow(|state| {
                state
                    .as_ref()
                    .is_some_and(|blank| blank.hwnd == hwnd && blank.input_armed(Instant::now()))
            }) {
                finish_blank(hwnd, "Escape");
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            finish_blank(hwnd, "window close");
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCDESTROY => {
            let state = BLANK.with_borrow_mut(|state| {
                if state.as_ref().is_some_and(|blank| blank.hwnd == hwnd) {
                    state.take()
                } else {
                    None
                }
            });
            if state.is_some() {
                let _ = KillTimer(hwnd, TIMER_ID);
                drop(state);
            }
            DefWindowProcW(hwnd, msg, key, data)
        }
        _ => DefWindowProcW(hwnd, msg, key, data),
    }
}

fn create_blank(awake_active: bool) -> Result<HWND, String> {
    let epoch = DISMISS_EPOCH.load(Ordering::Relaxed);
    let instance = unsafe { GetModuleHandleW(None) }
        .map(|module| HINSTANCE(module.0))
        .map_err(|error| format!("无法初始化黑屏窗口：{error}"))?;
    let name = w!("OpenRevoBlankScreen");
    if !*CLASS_READY.get_or_init(|| unsafe {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(blank_proc),
            hInstance: instance,
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            lpszClassName: name,
            ..Default::default()
        }) != 0
    }) {
        return Err("无法注册黑屏窗口。".into());
    }

    let (x, y, width, height) = virtual_bounds().ok_or("无法取得显示器范围，未进入黑屏。")?;
    // Only combine DisplayRequired with an existing task lease. With no lease,
    // this is just a black cover and normal Windows idle policy still applies.
    let display_hold = awake_active.then(DisplayHold::start).transpose()?;
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            name,
            w!("OpenRevo"),
            WS_POPUP,
            x,
            y,
            width,
            height,
            None,
            None,
            instance,
            None,
        )
    }
    .map_err(|error| format!("无法创建黑屏窗口：{error}"))?;
    if unsafe { SetTimer(hwnd, TIMER_ID, POLL_MS, None) } == 0 {
        let _ = unsafe { DestroyWindow(hwnd) };
        return Err("无法启动黑屏恢复计时器，未进入黑屏。".into());
    }
    BLANK.with_borrow_mut(|state| {
        *state = Some(Blank {
            hwnd,
            dismiss_epoch: epoch,
            armed_at: Instant::now() + GRACE,
            resize_pending: false,
            click_started: false,
            _display_hold: display_hold,
        })
    });
    Ok(hwnd)
}

fn toggle_blank() -> Result<(), String> {
    if let Some((hwnd, armed)) = BLANK.with_borrow(|state| {
        state
            .as_ref()
            .map(|blank| (blank.hwnd, blank.input_armed(Instant::now())))
    }) {
        // Ignore duplicate activations arriving during the opening click.
        if armed {
            finish_blank(hwnd, "screen action repeated");
        }
        return Ok(());
    }
    let hwnd = create_blank(background_awake::try_active()?)?;
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        // Focus allows Escape when Windows grants it. A click on the cover
        // is always available, even when another window retains focus.
        let _ = SetForegroundWindow(hwnd);
        if !IsWindowVisible(hwnd).as_bool() {
            let _ = DestroyWindow(hwnd);
            return Err("黑屏窗口未能显示。".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_off_requires_confirmed_classic_s3() {
        assert_eq!(choose_mode(None), ScreenOffMode::Blank);
        for (modern, classic_s3, expected) in [
            (true, false, ScreenOffMode::Blank),
            (true, true, ScreenOffMode::Blank),
            (false, false, ScreenOffMode::Blank),
            (false, true, ScreenOffMode::MonitorPowerOff),
        ] {
            assert_eq!(
                choose_mode(Some(SleepCapabilities { modern, classic_s3 })),
                expected
            );
        }
    }

    #[test]
    fn cover_ignores_early_input_and_only_closes_on_observed_session_end() {
        let now = Instant::now();
        let blank = Blank {
            hwnd: HWND::default(),
            dismiss_epoch: 7,
            armed_at: now + GRACE,
            resize_pending: false,
            click_started: false,
            _display_hold: None,
        };
        assert!(!blank.input_armed(now));
        assert!(blank.input_armed(now + GRACE));
        assert_eq!(blank.dismiss_reason(7, None), None);
        assert_eq!(blank.dismiss_reason(7, Some(false)), None); // standalone
        assert!(blank.dismiss_reason(8, None).is_some()); // lock or suspend
    }

    #[test]
    #[ignore = "requires creating an isolated Windows desktop; never switches the active desktop"]
    fn visible_cover_survives_display_changes_and_mouse_noise() {
        use std::ffi::c_void;
        use windows::{core::PCWSTR, Win32::Foundation::BOOL};

        #[link(name = "user32")]
        extern "system" {
            fn CreateDesktopW(
                name: PCWSTR,
                device: PCWSTR,
                mode: *const c_void,
                flags: u32,
                access: u32,
                sa: *const c_void,
            ) -> isize;
            fn GetThreadDesktop(thread_id: u32) -> isize;
            fn SetThreadDesktop(desktop: isize) -> BOOL;
            fn CloseDesktop(desktop: isize) -> BOOL;
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentThreadId() -> u32;
        }

        struct Desktop {
            prior: isize,
            private: isize,
        }
        impl Drop for Desktop {
            fn drop(&mut self) {
                if let Some(hwnd) =
                    BLANK.with_borrow(|state| state.as_ref().map(|blank| blank.hwnd))
                {
                    let _ = unsafe { DestroyWindow(hwnd) };
                }
                unsafe {
                    let _ = SetThreadDesktop(self.prior);
                    let _ = CloseDesktop(self.private);
                }
            }
        }
        let prior = unsafe { GetThreadDesktop(GetCurrentThreadId()) };
        let name: Vec<u16> = format!("OpenRevoBlankTest-{}", std::process::id())
            .encode_utf16()
            .chain([0])
            .collect();
        // DESKTOP_READOBJECTS | DESKTOP_CREATEWINDOW | DESKTOP_WRITEOBJECTS
        let private = unsafe {
            CreateDesktopW(
                PCWSTR(name.as_ptr()),
                PCWSTR::null(),
                std::ptr::null(),
                0,
                0x83,
                std::ptr::null(),
            )
        };
        assert_ne!(private, 0, "{}", windows::core::Error::from_win32());
        let _desktop = Desktop { prior, private };
        assert!(
            unsafe { SetThreadDesktop(private) }.as_bool(),
            "{}",
            windows::core::Error::from_win32()
        );

        for key_exit in [true, false] {
            let hwnd = create_blank(false).unwrap();
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            assert!(unsafe { IsWindowVisible(hwnd) }.as_bool());
            let until = Instant::now() + Duration::from_secs(3);
            while Instant::now() < until {
                unsafe {
                    SendMessageW(hwnd, WM_MOUSEMOVE, WPARAM(0), LPARAM(0));
                    SendMessageW(hwnd, WM_LBUTTONUP, WPARAM(0), LPARAM(0)); // no preceding press
                    SendMessageW(hwnd, WM_DISPLAYCHANGE, WPARAM(0), LPARAM(0));
                    SendMessageW(hwnd, WM_DPICHANGED, WPARAM(0), LPARAM(0));
                    SendMessageW(hwnd, WM_TIMER, WPARAM(TIMER_ID), LPARAM(0));
                }
                assert!(unsafe { IsWindowVisible(hwnd) }.as_bool());
                std::thread::sleep(Duration::from_millis(100));
            }
            unsafe {
                if key_exit {
                    SendMessageW(hwnd, WM_KEYDOWN, WPARAM(VK_ESCAPE.0 as usize), LPARAM(0));
                } else {
                    SendMessageW(hwnd, WM_LBUTTONDOWN, WPARAM(0), LPARAM(0));
                    SendMessageW(hwnd, WM_LBUTTONUP, WPARAM(0), LPARAM(0));
                }
            }
            assert!(!unsafe { IsWindow(hwnd) }.as_bool());
        }
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn native_blank_creates_and_destroys_without_turning_off_display() {
        // Exercise the actual Win32 creation and teardown, never ShowWindow or
        // monitor power-off: safe with other desktop applications active.
        let hwnd = create_blank(false).unwrap();
        assert!(unsafe { IsWindow(hwnd) }.as_bool());
        assert!(!unsafe { IsWindowVisible(hwnd) }.as_bool());
        assert!(BLANK.with_borrow(|state| state.as_ref().unwrap()._display_hold.is_none()));
        unsafe { SendMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0)) };
        assert!(!unsafe { IsWindow(hwnd) }.as_bool());

        let hwnd = create_blank(true).unwrap();
        assert!(BLANK.with_borrow(|state| state.as_ref().unwrap()._display_hold.is_some()));
        assert!(!unsafe { IsWindowVisible(hwnd) }.as_bool());
        // No task lease exists in the test process; the actual callback
        // must tear down both the cover and its scoped power request.
        unsafe { SendMessageW(hwnd, WM_TIMER, WPARAM(TIMER_ID), LPARAM(0)) };
        assert!(!unsafe { IsWindow(hwnd) }.as_bool());
        assert!(BLANK.with_borrow(|state| state.is_none()));
    }
}
