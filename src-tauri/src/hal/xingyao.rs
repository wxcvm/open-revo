use super::{declarative, vault::xingyao as spec};

pub fn is_active() -> bool {
    declarative::load_matched_manifest().is_some_and(|model| model.id == spec::MODEL_ID)
}

#[path = "stx_native.rs"]
mod native;
use openrevo_hardware::{Action, Snapshot};
use std::{sync::atomic::{AtomicU64, Ordering}, time::{Duration, Instant}};

pub(crate) fn via_service() -> bool {
    crate::system::desktop_session::standard_panel() && is_active()
}

// Coalesce adjacent mode/fan samples. Only an explicit charge query opens PMC2.
// A lost write response must never trigger a second write or a raw fallback.
static SAMPLE: parking_lot::Mutex<Option<(u64, Instant, Snapshot)>> = parking_lot::Mutex::new(None);
static SAMPLE_EPOCH: AtomicU64 = AtomicU64::new(0);
static TELEMETRY_FLIGHT: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
fn invalidate_sample() {
    SAMPLE_EPOCH.fetch_add(1, Ordering::AcqRel);
    *SAMPLE.lock() = None;
}
fn request(action: Action) -> Result<Snapshot, String> {
    let result = openrevo_hardware::request(action);
    static LOGGED: std::sync::Once = std::sync::Once::new();
    LOGGED.call_once(|| match &result {
        Ok(s) => crate::system::boot_trace::boot_log(
            "HW_SERVICE",
            &format!("Mode {:?}, fans {:?}, timer {:?}", s.mode, s.fans, s.timer),
        ),
        Err(e) => crate::system::boot_trace::boot_log("HW_SERVICE", &format!("Service unavailable: {e}")),
    });
    result
}
pub(crate) fn exchange(action: Action) -> Result<Snapshot, String> {
    if !matches!(action, Action::Telemetry {} | Action::Status {} | Action::ChargeStatus {})
        && crate::system::config::load_config().use_vendor_bus
    {
        return Err("已选择厂商通道，未写入原生硬件".into());
    }
    if matches!(action, Action::Telemetry {}) {
        // Only adjacent telemetry calls coalesce. No status/control/charge
        // request waits behind an IPC roundtrip while the sample mutex is held.
        let _flight = TELEMETRY_FLIGHT.try_lock_for(Duration::from_millis(1200))
            .ok_or("遥测读取进行中（本次未发送）")?;
        let epoch = SAMPLE_EPOCH.load(Ordering::Acquire);
        if let Some((cached_epoch, at, data)) = SAMPLE.lock().as_ref() {
            if *cached_epoch == epoch && at.elapsed() < Duration::from_millis(850) {
                return Ok(data.clone());
            }
        }
        let result = request(action)?;
        let mut last = SAMPLE.lock();
        if SAMPLE_EPOCH.load(Ordering::Acquire) == epoch {
            *last = Some((epoch, Instant::now(), result.clone()));
        }
        return Ok(result);
    }
    if matches!(action, Action::Status {} | Action::ChargeStatus {}) {
        return request(action);
    }
    // Never reuse telemetry sampled across either side of a control request,
    // including a failed/unknown response. No write retry or raw fallback.
    invalidate_sample();
    let result = request(action);
    invalidate_sample();
    result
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
