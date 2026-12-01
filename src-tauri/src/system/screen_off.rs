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
        UI::{
            Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
            WindowsAndMessaging::*,
        },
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
    last_input: u32,
    awake_generation: Option<u64>,
    _display_hold: Option<DisplayHold>,
}

impl Blank {
    fn poll_dismiss(
        &mut self,
        now: Instant,
        input: Option<u32>,
        epoch: u64,
        lease_ended: bool,
    ) -> bool {
        if self.dismiss_epoch != epoch || lease_ended {
            return true;
        }
        // Fail open if user interaction can no longer be observed.
        let Some(input) = input else { return true };
        if now < self.armed_at {
            self.last_input = input;
            return false;
        }
        self.last_input != input
    }
}

pub(super) fn dismiss_blank() {
    // A lock, suspend or resume may arrive on the power-watcher thread. The
    // owner closes the cover and its request on the next tick.
    DISMISS_EPOCH.fetch_add(1, Ordering::Relaxed);
}

fn last_input() -> Option<u32> {
    let mut input = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetLastInputInfo(&mut input) }
        .as_bool()
        .then_some(input.dwTime)
}

unsafe extern "system" fn blank_proc(hwnd: HWND, msg: u32, key: WPARAM, data: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER if key.0 == TIMER_ID => {
            let close = BLANK.with_borrow_mut(|state| {
                state.as_mut().is_some_and(|blank| {
                    blank.poll_dismiss(
                        Instant::now(),
                        last_input(),
                        DISMISS_EPOCH.load(Ordering::Relaxed),
                        blank.awake_generation.is_some_and(|generation| {
                            background_awake::try_active_generation()
                                .is_ok_and(|current| current != Some(generation))
                        }),
                    )
                })
            });
            if close {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_CLOSE | WM_DISPLAYCHANGE | WM_DPICHANGED => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATEANDEAT as isize),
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

fn create_blank(awake_generation: Option<u64>) -> Result<HWND, String> {
    let epoch = DISMISS_EPOCH.load(Ordering::Relaxed);
    let input = last_input().ok_or("无法监听键鼠恢复，未进入黑屏。")?;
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

    let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    if width <= 0 || height <= 0 {
        return Err("无法取得显示器范围，未进入黑屏。".into());
    }
    // Only combine DisplayRequired with an existing task lease. With no lease,
    // this is just a black cover and normal Windows idle policy still applies.
    let display_hold = awake_generation.map(|_| DisplayHold::start()).transpose()?;
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            name,
            w!("OpenRevo"),
            WS_POPUP,
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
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
            last_input: input,
            awake_generation,
            _display_hold: display_hold,
        })
    });
    Ok(hwnd)
}

fn toggle_blank() -> Result<(), String> {
    if let Some(hwnd) = BLANK.with_borrow(|state| state.as_ref().map(|blank| blank.hwnd)) {
        return unsafe { DestroyWindow(hwnd) }.map_err(|error| format!("无法退出黑屏：{error}"));
    }
    let hwnd = create_blank(background_awake::try_active_generation()?)?;
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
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
    fn input_after_grace_or_lease_end_dismisses_cover() {
        let now = Instant::now();
        let mut blank = Blank {
            hwnd: HWND::default(),
            dismiss_epoch: 7,
            armed_at: now + GRACE,
            last_input: 1,
            awake_generation: Some(9),
            _display_hold: None,
        };
        assert!(!blank.poll_dismiss(now, Some(2), 7, false));
        assert!(!blank.poll_dismiss(now + GRACE, Some(2), 7, false));
        assert!(blank.poll_dismiss(now + GRACE, Some(3), 7, false));
        assert!(blank.poll_dismiss(now, Some(2), 7, true)); // stopped, expired or renewed
        assert!(blank.poll_dismiss(now, Some(2), 8, false)); // lock / suspend
        assert!(blank.poll_dismiss(now, None, 7, false));
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn native_blank_creates_and_destroys_without_turning_off_display() {
        // Exercise the actual Win32 creation and teardown, never ShowWindow or
        // monitor power-off: safe with other desktop applications active.
        let hwnd = create_blank(None).unwrap();
        assert!(unsafe { IsWindow(hwnd) }.as_bool());
        assert!(!unsafe { IsWindowVisible(hwnd) }.as_bool());
        assert!(BLANK.with_borrow(|state| state.as_ref().unwrap()._display_hold.is_none()));
        toggle_blank().unwrap();
        assert!(!unsafe { IsWindow(hwnd) }.as_bool());

        let hwnd = create_blank(Some(u64::MAX)).unwrap();
        assert!(BLANK.with_borrow(|state| state.as_ref().unwrap()._display_hold.is_some()));
        assert!(!unsafe { IsWindowVisible(hwnd) }.as_bool());
        // The injected generation is not a real lease; the actual Win32
        // callback must tear down both the cover and its scoped power request.
        unsafe { SendMessageW(hwnd, WM_TIMER, WPARAM(TIMER_ID), LPARAM(0)) };
        assert!(!unsafe { IsWindow(hwnd) }.as_bool());
        assert!(BLANK.with_borrow(|state| state.is_none()));
    }
}
