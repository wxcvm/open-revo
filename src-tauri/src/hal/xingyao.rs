use super::{declarative, vault::xingyao as spec};

pub fn is_active() -> bool {
    declarative::load_matched_manifest().is_some_and(|model| model.id == spec::MODEL_ID)
}

#[path = "stx_native.rs"]
mod native;
use openrevo_hardware::{Action, Snapshot};
use std::time::{Duration, Instant};

pub(crate) fn via_service() -> bool {
    crate::system::desktop_session::standard_panel() && is_active()
}

// Coalesce adjacent mode/fan samples. Only an explicit charge query opens PMC2.
// A lost write response must never trigger a second write or a raw fallback.
static SAMPLE: parking_lot::Mutex<Option<(Instant, Snapshot)>> = parking_lot::Mutex::new(None);
pub(crate) fn exchange(action: Action) -> Result<Snapshot, String> {
    let mut last = SAMPLE.lock();
    if matches!(action, Action::Telemetry {}) {
        if let Some((at, data)) = last.as_ref() {
            if at.elapsed() < Duration::from_millis(850) {
                return Ok(data.clone());
            }
        }
    }
    if !matches!(action, Action::Telemetry {} | Action::Status {})
        && crate::system::config::load_config().use_vendor_bus
    {
        return Err("已选择厂商通道，未写入原生硬件".into());
    }
    *last = None;
    let result = openrevo_hardware::request(action);
    static LOGGED: std::sync::Once = std::sync::Once::new();
    LOGGED.call_once(|| match &result {
        Ok(s) => crate::system::boot_trace::boot_log(
            "HW_SERVICE",
            &format!("Mode {:?}, fans {:?}, timer {:?}", s.mode, s.fans, s.timer),
        ),
        Err(e) => {
            crate::system::boot_trace::boot_log("HW_SERVICE", &format!("Service unavailable: {e}"))
        }
    });
    let result = result?;
    *last = Some((Instant::now(), result.clone()));
    Ok(result)
}

pub fn read_timer() -> Result<u32, String> {
    if !via_service() {
        return native::read_timer();
    }
    let s = exchange(Action::Telemetry {})?;
    s.timer.map(u32::from).ok_or_else(|| s.warnings.join("；"))
}
pub fn read_mode() -> Result<u8, String> {
    if !via_service() {
        return native::read_mode();
    }
    let s = exchange(Action::Telemetry {})?;
    s.mode.ok_or_else(|| s.warnings.join("；"))
}
pub fn read_fans() -> Result<(u16, u16), String> {
    if !via_service() {
        return native::read_fans();
    }
    let s = exchange(Action::Telemetry {})?;
    s.fans.ok_or_else(|| s.warnings.join("；"))
}
pub fn set_mode(value: u8) -> Result<(), String> {
    if !via_service() {
        return native::set_mode(value);
    }
    let expected = read_mode()?;
    exchange(Action::Mode { expected, value }).map(|_| ())
}
pub fn set_timer(seconds: u32) -> Result<(), String> {
    if !via_service() {
        return native::set_timer(seconds);
    }
    let seconds = u16::try_from(seconds).map_err(|_| "背光延时超出范围")?;
    let expected = read_timer()? as u16;
    exchange(Action::Timer { expected, seconds }).map(|_| ())
}
