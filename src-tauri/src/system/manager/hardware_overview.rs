//! Standard-user Windows telemetry. No EC, GPU vendor driver, firmware, or restore work.
use parking_lot::Mutex;
use serde::Serialize;
use std::{sync::OnceLock, time::{Duration, Instant}};
use windows::Win32::{
    Foundation::FILETIME,
    System::Threading::GetSystemTimes,
    System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
};
use winreg::{enums::HKEY_LOCAL_MACHINE, RegKey};

#[derive(Serialize)]
pub(crate) struct Snapshot {
    cpu_name: Option<String>,
    cpu_percent: Option<u32>,
    gpu_3d_percent: Option<u32>,
    memory: Option<crate::system::sysinfo::MemoryStats>,
    battery_percent: Option<u8>,
    on_ac: Option<bool>,
}

#[derive(Clone, Copy)]
struct Counters { idle: u64, kernel: u64, user: u64 }

fn cpu_percent(before: Counters, after: Counters) -> Option<u32> {
    let idle = after.idle.checked_sub(before.idle)?;
    let total = after.kernel.checked_sub(before.kernel)?
        .checked_add(after.user.checked_sub(before.user)?)?;
    let busy = total.checked_sub(idle)?;
    (total > 0).then(|| (100.0 * busy as f64 / total as f64).round() as u32)
}

fn usage() -> Option<u32> {
    type Sample = (Instant, Counters, Option<u32>);
    static PREVIOUS: Mutex<Option<Sample>> = Mutex::new(None);
    let mut previous = PREVIOUS.lock();
    let now = Instant::now();
    if let Some((at, _, value)) = *previous {
        if now.duration_since(at) < Duration::from_millis(300) {
            return value;
        }
    }
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).ok()?; }
    let next = Counters {
        idle: super::win::filetime(idle),
        kernel: super::win::filetime(kernel),
        user: super::win::filetime(user),
    };
    let value = previous.and_then(|(_, before, _)| cpu_percent(before, next));
    *previous = Some((now, next, value));
    value
}

fn collect() -> Snapshot {
    static CPU_NAME: OnceLock<Option<String>> = OnceLock::new();
    let cpu_name = CPU_NAME.get_or_init(|| {
        let name: String = RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0").ok()?
            .get_value("ProcessorNameString").ok()?;
        (!name.trim().is_empty()).then(|| name.trim().to_owned())
    }).clone();
    let memory = crate::system::sysinfo::read_memory();
    let mut power = SYSTEM_POWER_STATUS::default();
    let known = unsafe { GetSystemPowerStatus(&mut power) }.is_ok();
    Snapshot {
        cpu_name,
        cpu_percent: usage(),
        gpu_3d_percent: crate::system::gpu_engine::sample_usage_checked(),
        memory: (memory.total_mb != 0).then_some(memory),
        battery_percent: (known && power.BatteryFlag & 128 == 0 && power.BatteryLifePercent <= 100)
            .then_some(power.BatteryLifePercent),
        on_ac: match (known, power.ACLineStatus) {
            (true, 0) => Some(false),
            (true, 1) => Some(true),
            _ => None,
        },
    }
}

#[tauri::command]
pub(crate) async fn manager_hardware_overview(window: tauri::WebviewWindow) -> Result<Snapshot, String> {
    super::authorize(&window, true)?;
    super::blocking(|| Ok(collect())).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_delta_does_not_count_idle_as_kernel_work() {
        let a = Counters { idle: 100, kernel: 200, user: 300 };
        let b = Counters { idle: 170, kernel: 280, user: 320 };
        assert_eq!(cpu_percent(a, b), Some(30));
        assert_eq!(cpu_percent(a, a), None);
        assert_eq!(cpu_percent(b, a), None);
        assert_eq!(cpu_percent(a, Counters { idle: 201, ..b }), None);
    }
}
