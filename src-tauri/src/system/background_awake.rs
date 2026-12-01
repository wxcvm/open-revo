//! An independent Windows idle-sleep request with an optional finite battery policy.
use super::battery_awake;
use parking_lot::Mutex;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Emitter, Manager};
use windows::{
    core::PWSTR,
    Win32::{
        Foundation::HANDLE,
        System::{
            Power::{
                GetPwrCapabilities, GetSystemPowerStatus, PowerClearRequest, PowerCreateRequest,
                PowerRequestSystemRequired, PowerSetRequest, SYSTEM_POWER_CAPABILITIES,
                SYSTEM_POWER_STATUS,
            },
            Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0},
        },
    },
};

const REASON: &str = "OpenRevo Background Awake";
const MAX_MINUTES: u16 = 1440;
pub(crate) const EVENT: &str = "background-awake-state-changed";
pub(crate) const STATUS_EVENT: &str = "background-awake-status-changed";

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EndReason {
    Manual,
    TimerElapsed,
    SystemSleep,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Supply {
    Ac,
    Battery,
    Unknown,
}

#[derive(Clone, serde::Serialize)]
pub struct AwakeStatus {
    pub enabled: bool,
    pub remaining_ms: Option<u64>,
    pub(crate) duration_minutes: Option<u16>,
    pub(crate) end_reason: Option<EndReason>,
    pub(crate) limited_on_battery: bool,
    power_source: Supply,
    modern_standby: Option<bool>,
    pub(crate) battery_session: bool,
    pub(crate) battery_confirmed: bool,
    battery_available: bool,
    pub(crate) battery_restore_error: Option<String>,
}

struct Lease {
    request: Option<OwnedHandle>,
    deadline: Option<Instant>,
    duration_minutes: Option<u16>,
    end_reason: Option<EndReason>,
    generation: u64,
    timer: Option<JoinHandle<()>>,
    battery: Option<battery_awake::Change>,
    battery_record: Option<PathBuf>,
    battery_restore_error: Option<String>,
}

impl Lease {
    const fn new() -> Self {
        Self {
            request: None,
            deadline: None,
            duration_minutes: None,
            end_reason: None,
            generation: 0,
            timer: None,
            battery: None,
            battery_record: None,
            battery_restore_error: None,
        }
    }

    fn begin(
        &mut self,
        minutes: Option<u16>,
        now: Instant,
        battery: bool,
    ) -> Result<Option<Instant>, String> {
        if self.battery.is_some() {
            return Err("先结束当前限时电池任务，再开启新的保活。".into());
        }
        let deadline = match minutes {
            Some(value @ 1..=MAX_MINUTES) => Some(now + Duration::from_secs(u64::from(value) * 60)),
            Some(_) => return Err(format!("定时保活时长须在 1–{MAX_MINUTES} 分钟之间")),
            None => None,
        };
        // Establish the replacement before dropping the old handle. Windows
        // may already have terminated the old request under its battery policy.
        // This is done only for an explicit start/renewal, never by a watchdog.
        let mut next = None;
        apply(&mut next, true)?;
        if battery {
            let minutes = minutes.ok_or("限时电池任务需要有限时长。")?;
            let path = self
                .battery_record
                .as_deref()
                .ok_or("电池恢复记录目录不可用。")?;
            match battery_awake::begin(path, minutes) {
                Ok(record) => {
                    self.battery = Some(record);
                    self.battery_restore_error = None;
                }
                Err(error) => {
                    self.recover_battery();
                    return Err(error);
                }
            }
        }
        let mut previous = std::mem::replace(&mut self.request, next);
        let _ = apply(&mut previous, false);
        if let Some(previous) = self.timer.take() {
            previous.abort();
        }
        self.generation = self.generation.wrapping_add(1);
        self.deadline = deadline;
        self.duration_minutes = minutes;
        self.end_reason = None;
        Ok(deadline)
    }

    fn stop(&mut self, reason: EndReason) -> bool {
        if self.request.is_none() {
            self.recover_battery();
            return false;
        }
        let _ = apply(&mut self.request, false);
        if let Some(previous) = self.timer.take() {
            previous.abort();
        }
        self.generation = self.generation.wrapping_add(1);
        self.deadline = None;
        self.duration_minutes = None;
        self.end_reason = Some(reason);
        self.battery = None;
        self.recover_battery();
        true
    }

    fn recover_battery(&mut self) {
        if let Some(path) = &self.battery_record {
            self.battery_restore_error = battery_awake::recover(path).err();
            if let Some(error) = &self.battery_restore_error {
                crate::log_warn!("AWAKE", "电池睡眠设置恢复待处理：{error}");
            }
        }
    }

    fn expire(&mut self, generation: u64, now: Instant) -> bool {
        if self.generation != generation || !self.deadline.is_some_and(|deadline| deadline <= now) {
            return false;
        }
        // This runs on the timer itself; discard the handle without aborting this task.
        self.timer.take();
        self.stop(EndReason::TimerElapsed)
    }

    fn status(&self, power_source: Supply, modern_standby: Option<bool>) -> AwakeStatus {
        let battery_confirmed = self
            .battery
            .as_ref()
            .is_some_and(battery_awake::still_applied);
        AwakeStatus {
            enabled: self.request.is_some(),
            remaining_ms: self
                .deadline
                .map(|d| d.saturating_duration_since(Instant::now()).as_millis() as u64),
            duration_minutes: self.duration_minutes,
            end_reason: self.end_reason,
            limited_on_battery: modern_standby == Some(true)
                && power_source == Supply::Battery
                && !battery_confirmed,
            power_source,
            modern_standby,
            battery_session: self.battery.is_some(),
            battery_confirmed,
            battery_available: self.battery_record.is_some(),
            battery_restore_error: self.battery_restore_error.clone(),
        }
    }
}

static REQUEST: Mutex<Lease> = Mutex::new(Lease::new());
static NOTIFY_APP: OnceLock<AppHandle> = OnceLock::new();
static SLEEP_CAPABILITIES: OnceLock<Option<SleepCapabilities>> = OnceLock::new();

#[derive(Clone, Copy)]
pub(super) struct SleepCapabilities {
    pub modern: bool,
    pub classic_s3: bool,
}

pub(super) fn sleep_capabilities() -> Option<SleepCapabilities> {
    *SLEEP_CAPABILITIES.get_or_init(|| {
        let mut caps = SYSTEM_POWER_CAPABILITIES::default();
        unsafe { GetPwrCapabilities(&mut caps) }
            .as_bool()
            .then_some(SleepCapabilities {
                modern: caps.AoAc.as_bool(),
                classic_s3: caps.SystemS3.as_bool(),
            })
    })
}

fn power_context() -> (Supply, Option<bool>) {
    let modern_standby = sleep_capabilities().map(|caps| caps.modern);
    let mut status = SYSTEM_POWER_STATUS::default();
    let source = match unsafe { GetSystemPowerStatus(&mut status) }.map(|()| status.ACLineStatus) {
        Ok(0) => Supply::Battery,
        Ok(1) => Supply::Ac,
        _ => Supply::Unknown,
    };
    (source, modern_standby)
}

pub(crate) fn bind(app: &AppHandle) {
    NOTIFY_APP.get_or_init(|| {
        match app.path().app_local_data_dir().and_then(|dir| {
            std::fs::create_dir_all(&dir)?;
            Ok(dir.join("awake-battery-recovery-v1.json"))
        }) {
            Ok(path) => {
                let mut lease = REQUEST.lock();
                lease.battery_record = Some(path);
                lease.recover_battery();
            }
            Err(error) => crate::log_warn!("AWAKE", "电池恢复记录目录不可用：{error}"),
        }
        app.clone()
    });
}

pub(super) fn create_request(reason: &str) -> windows::core::Result<OwnedHandle> {
    let mut reason = reason
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let context = REASON_CONTEXT {
        Version: 0, // POWER_REQUEST_CONTEXT_VERSION
        Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
        Reason: REASON_CONTEXT_0 {
            SimpleReasonString: PWSTR(reason.as_mut_ptr()),
        },
    };
    // Windows copies the reason. Closing the sole handle releases the request,
    // including on application exit or an error before storing it.
    unsafe { PowerCreateRequest(&context).map(|handle| OwnedHandle::from_raw_handle(handle.0)) }
}

fn acquire() -> windows::core::Result<OwnedHandle> {
    let owned = create_request(REASON)?;
    let handle = HANDLE(owned.as_raw_handle());
    unsafe { PowerSetRequest(handle, PowerRequestSystemRequired)? };
    Ok(owned)
}

fn apply(request: &mut Option<OwnedHandle>, enabled: bool) -> Result<bool, String> {
    if enabled && request.is_none() {
        *request = Some(acquire().map_err(|err| format!("Windows 未接受后台保活请求：{err}"))?);
    } else if !enabled {
        if let Some(handle) = request.take() {
            // Windows may already have cleared the request on explicit sleep.
            // Closing the sole handle also removes any remaining request.
            let _ = unsafe {
                PowerClearRequest(HANDLE(handle.as_raw_handle()), PowerRequestSystemRequired)
            };
        }
    }
    Ok(request.is_some())
}

pub(crate) fn active() -> bool {
    REQUEST.lock().request.is_some()
}

pub(super) fn try_active_generation() -> Result<Option<u64>, &'static str> {
    // The black-cover window must not block its Win32 message pump behind a
    // power-plan write on the awake worker. Its next tick can sample again.
    let lease = REQUEST.try_lock().ok_or("保活状态正在更新，请重试。")?;
    Ok((lease.request.is_some() && !lease.deadline.is_some_and(|end| Instant::now() >= end))
        .then_some(lease.generation))
}

fn publish(app: &AppHandle, failed: bool) {
    let ui = app.clone();
    let _ = app.run_on_main_thread(move || {
        let status = get_background_awake_status();
        super::tray::update_background_awake(&status, failed && !status.enabled);
        let _ = ui.emit(EVENT, status.enabled);
        let _ = ui.emit(STATUS_EVENT, status);
    });
}

fn update(
    app: &AppHandle,
    enabled: Option<bool>,
    minutes: Option<u16>,
    battery: bool,
) -> Result<bool, String> {
    bind(app);
    let result = {
        let mut lease = REQUEST.lock();
        let enable = enabled.unwrap_or(lease.request.is_none());
        if !enable {
            lease.stop(EndReason::Manual);
            lease.battery_restore_error.clone().map_or(Ok(false), Err)
        } else {
            lease
                .begin(minutes, Instant::now(), battery)
                .map(|deadline| {
                    if let Some(deadline) = deadline {
                        let app = app.clone();
                        let generation = lease.generation;
                        lease.timer = Some(tauri::async_runtime::spawn(async move {
                            tokio::time::sleep_until(deadline.into()).await;
                            let expired = REQUEST.lock().expire(generation, Instant::now());
                            if expired {
                                publish(&app, false);
                            }
                        }));
                    }
                    true
                })
        }
    };
    publish(app, result.is_err());
    result
}

pub(crate) fn toggle_from_tray(app: &AppHandle) {
    if let Err(error) = update(app, None, None, false) {
        crate::log_warn!("AWAKE", "{error}");
    }
}

pub(crate) fn start_timed_from_tray(app: &AppHandle, minutes: u16) {
    if let Err(error) = update(app, Some(true), Some(minutes), false) {
        crate::log_warn!("AWAKE", "{error}");
    }
}

pub(crate) fn release() {
    REQUEST.lock().stop(EndReason::Manual);
}

pub(crate) fn release_for_sleep() {
    // A real sleep transition (whether due to a user action or OS policy) ends
    // this lease. Normal locking and screen-off events never release it.
    let stopped = REQUEST.lock().stop(EndReason::SystemSleep);
    if stopped {
        power_context_changed();
    }
}

pub(crate) fn power_context_changed() {
    if let Some(app) = NOTIFY_APP.get() {
        publish(app, false);
    }
}

#[tauri::command]
pub fn get_background_awake() -> bool {
    active()
}

#[tauri::command]
pub fn get_background_awake_status() -> AwakeStatus {
    let (source, s0) = power_context();
    REQUEST.lock().status(source, s0)
}

#[tauri::command]
pub fn set_background_awake(
    window: tauri::WebviewWindow,
    enable: bool,
    minutes: Option<u16>,
    battery_session: Option<bool>,
) -> Result<bool, String> {
    if window.label() != "main" {
        super::manager::authorize_tools(&window)?;
    }
    update(
        window.app_handle(),
        Some(enable),
        minutes,
        battery_session.unwrap_or(false),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_awake_native_lifecycle_is_idempotent() {
        let mut request = None;
        assert!(!apply(&mut request, false).unwrap());
        assert!(apply(&mut request, true).unwrap());
        let original = request.as_ref().unwrap().as_raw_handle();
        assert!(apply(&mut request, true).unwrap());
        assert_eq!(original, request.as_ref().unwrap().as_raw_handle());
        assert!(!apply(&mut request, false).unwrap());
        assert!(!apply(&mut request, false).unwrap());
    }

    #[test]
    fn superseded_timer_cannot_release_new_request_and_invalid_duration_preserves_it() {
        let now = Instant::now();
        let mut lease = Lease::new();
        let original = lease.begin(Some(1), now, false).unwrap();
        let old_generation = lease.generation;
        let original_request = lease.request.as_ref().unwrap().as_raw_handle();
        let extended = lease.begin(Some(MAX_MINUTES), now, false).unwrap();
        assert_ne!(
            lease.request.as_ref().unwrap().as_raw_handle(),
            original_request
        );
        assert!(lease.begin(Some(0), now, false).is_err());
        assert!(lease.begin(Some(MAX_MINUTES + 1), now, false).is_err());
        assert!(lease.begin(None, now, true).is_err());
        let current_generation = lease.generation;
        assert!(!lease.expire(old_generation, original.unwrap()));
        assert!(!lease.expire(current_generation, original.unwrap()));
        assert!(lease.status(Supply::Ac, Some(true)).enabled);
        assert!(lease.expire(current_generation, extended.unwrap()));
        let after = lease.status(Supply::Ac, Some(true));
        assert!(!after.enabled);
        assert_eq!(after.end_reason, Some(EndReason::TimerElapsed));
        assert!(!lease.expire(current_generation, extended.unwrap()));
    }

    #[test]
    fn sleep_ends_the_lease_without_restart_and_dc_warning_is_not_a_success_claim() {
        let mut lease = Lease::new();
        assert!(!lease.stop(EndReason::SystemSleep));
        lease.begin(None, Instant::now(), false).unwrap();
        let before = lease.status(Supply::Battery, Some(true));
        assert!(before.limited_on_battery && before.enabled);
        assert!(lease.stop(EndReason::SystemSleep));
        assert!(!lease.stop(EndReason::Manual));
        let stopped = lease.status(Supply::Ac, Some(true));
        assert!(!stopped.enabled);
        assert_eq!(stopped.end_reason, Some(EndReason::SystemSleep));
        assert!(!stopped.limited_on_battery);
    }

    #[test]
    #[ignore = "requires elevated powercfg /requests for kernel readback"]
    fn background_awake_powercfg_readback() {
        use std::process::Command;
        fn matching_sections() -> Vec<String> {
            let powercfg = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                .join("System32")
                .join("powercfg.exe");
            let output = Command::new(powercfg).arg("/requests").output().unwrap();
            assert!(output.status.success(), "{:?}", output.status);
            let text = String::from_utf8_lossy(&output.stdout);
            let mut section = "UNKNOWN";
            let mut result = Vec::new();
            for line in text.lines().map(str::trim) {
                if let Some(label) = line.strip_suffix(':') {
                    section = label;
                } else if line == REASON {
                    result.push(section.to_owned());
                }
            }
            result
        }
        assert!(
            matching_sections().is_empty(),
            "existing matching request; leave it undisturbed"
        );
        let mut lease = Lease::new();
        lease.begin(None, Instant::now(), false).unwrap();
        assert_eq!(matching_sections(), ["SYSTEM"]);
        let handle = lease.request.as_ref().unwrap().as_raw_handle();
        // Shorten the fixture's starting age; release only after the real
        // monotonic deadline passes. No OS plan or sleep state is changed.
        let deadline = lease
            .begin(Some(1), Instant::now() - Duration::from_secs(55), false)
            .unwrap()
            .unwrap();
        assert_ne!(lease.request.as_ref().unwrap().as_raw_handle(), handle);
        assert_eq!(matching_sections(), ["SYSTEM"]);
        let generation = lease.generation;
        std::thread::sleep(
            deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(20),
        );
        assert!(lease.expire(generation, Instant::now()));
        assert!(
            matching_sections().is_empty(),
            "request must disappear after expiry"
        );
        let (supply, s0) = power_context();
        println!("POWER_REQUEST before=none active=SYSTEM renewed=SYSTEM after_timer=none; source={supply:?}; S0={s0:?}");
    }
}
