// Single service worker owns adapter transitions. Pipe only changes persisted
// typed intent; status reads cannot mutate the adapter. Durable journal survives
// abrupt service exits and never repeats an unconfirmed restart automatically.
use super::{
    mimo_native as native,
    mimo_policy::{self, Decision, Lease, Power, Reading},
};
use openrevo_hardware::MimoPolicyStatus;
use parking_lot::Mutex;
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        LazyLock,
    },
    time::{Duration, Instant},
};
use winreg::{
    enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE},
    RegKey,
};

const KEY: &str = r"SOFTWARE\OpenRevo\Ax210MimoPolicy";
const INTENT: &str = "Enabled";
const JOURNAL: &str = "Journal";
pub(crate) static WRITE_GATE: Mutex<()> = Mutex::new(());
static GENERATION: AtomicU64 = AtomicU64::new(0);
static RETRY: AtomicBool = AtomicBool::new(false);
static STATUS: LazyLock<Mutex<MimoPolicyStatus>> =
    LazyLock::new(|| Mutex::new(MimoPolicyStatus {
        message: "等待服务读取策略和网卡（尚未确认）".into(),
        ..Default::default()
    }));

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn load<T: winreg::types::FromRegValue>(name: &str) -> Result<Option<T>, String> {
    let key = match RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(KEY, KEY_READ) {
        Ok(k) => k,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(err(e)),
    };
    match key.get_value(name) {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(err(e)),
    }
}
fn save<T: winreg::types::ToRegValue>(name: &str, value: &T) -> Result<(), String> {
    let (key, _) = RegKey::predef(HKEY_LOCAL_MACHINE)
        .create_subkey_with_flags(KEY, KEY_READ | KEY_WRITE)
        .map_err(err)?;
    key.set_value(name, value).map_err(err)?;
    use windows::Win32::System::Registry::{RegFlushKey, HKEY};
    unsafe { RegFlushKey(HKEY(key.raw_handle().cast())).ok().map_err(err) }
}
fn enabled() -> Result<bool, String> {
    match load::<u32>(INTENT)? {
        None | Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => Err("MIMO 策略配置无效".into()),
    }
}
fn lease() -> Result<Option<Lease>, String> {
    match load::<String>(JOURNAL)? {
        None => Ok(None),
        Some(s) => serde_json::from_str(&s).map_err(err),
    }
}
fn save_lease(l: Option<&Lease>) -> Result<(), String> {
    save(JOURNAL, &serde_json::to_string(&l).map_err(err)?)?;
    let mut s = STATUS.lock();
    s.restore_pending = l.is_some();
    s.original_value = l.map(|l| l.before.value.clone());
    Ok(())
}
pub fn status() -> Result<MimoPolicyStatus, String> {
    // Memory-only readback: never block read status on registry flush, WMI
    // discovery or the write gate. The worker exposes pending vs verified.
    Ok(STATUS.lock().clone())
}
pub fn signal() {
    GENERATION.fetch_add(1, Ordering::AcqRel);
}
pub fn opt_in(expected: bool, next: bool) -> Result<MimoPolicyStatus, String> {
    let _gate = WRITE_GATE.try_lock_for(Duration::from_secs(2)).ok_or("MIMO 策略正在处理（本次未执行）")?;
    if enabled()? != expected {
        return Err("MIMO 策略已变化，请重新读取".into());
    }
    if expected == next {
        return status();
    }
    if next && !STATUS.lock().supported {
        return Err("当前未确认唯一受支持的 AX210".into());
    }
    STATUS.lock().message = "正在保存设置（尚未确认）".into();
    if let Err(e) = save(INTENT, &u32::from(next)) {
        STATUS.lock().message = format!("策略保存结果未知，等待后台重新读取：{e}");
        signal();
        return Err(format!("策略保存未确认，请刷新核对：{e}"));
    }
    {
        let mut s = STATUS.lock();
        s.enabled = next;
        s.message = "设置已保存，等待后台回读确认".into();
    }
    signal();
    status()
}
pub fn retry_restore() -> Result<MimoPolicyStatus, String> {
    if enabled()? || lease()?.is_none() {
        return Err("仅在关闭策略后恢复原值".into());
    }
    RETRY.store(true, Ordering::Release);
    STATUS.lock().message = "恢复请求已登记，等待后台回读确认".into();
    signal();
    status()
}
fn update(power: Power, l: Option<&Lease>, r: Option<&Reading>, message: String) {
    let mut s = STATUS.lock();
    s.power = match power {
        Power::Ac => "ac",
        Power::Battery => "battery",
        Power::Unknown => "unknown",
    }
    .into();
    s.supported = r.is_some();
    s.registry_value = r.map(|v| v.value.clone());
    s.original_value = l.map(|v| v.before.value.clone());
    s.restore_pending = l.is_some();
    s.message = message;
}
fn rollback(l: &mut Lease, power: Power, failure: &str) -> Result<(), String> {
    // At most one rollback attempt, only when independent re-read confirms
    // this exact owned override. Never retry failed/unknown restart on events.
    l.restore_attempted = true;
    save_lease(Some(l))?;
    match native::read() {
        Ok(r)
            if r.id == l.before.id
                && r.driver == l.before.driver
                && r.no_smps == l.before.no_smps =>
        {
            if r.value == l.before.value {
                update(
                    power,
                    Some(l),
                    Some(&r),
                    format!("{failure}；原值未改变，等待下次供电周期"),
                );
                return Ok(());
            }
            if r.value == l.before.no_smps && !failure.starts_with("restart-unconfirmed:") {
                if let Ok(after) = native::set(&r, &l.before.value, None, || Ok(())) {
                    update(
                        power,
                        Some(l),
                        Some(&after),
                        format!("{failure}；已回读恢复原值，等待下次供电周期"),
                    );
                    return Ok(());
                }
            }
            update(
                power,
                Some(l),
                Some(&r),
                format!("{failure}；结果未确认，停止自动重试"),
            );
        }
        _ => update(
            power,
            Some(l),
            None,
            format!("{failure}；状态未知，保留恢复记录"),
        ),
    }
    Ok(())
}
fn reconcile(
    power: Power,
    enabled: bool,
    explicit_retry: bool,
    stopping: bool,
) -> Result<(), String> {
    let mut l = lease()?;
    {
        let mut s = STATUS.lock();
        s.restore_pending = l.is_some();
        s.original_value = l.as_ref().map(|l| l.before.value.clone());
        s.registry_value = None;
        s.message = "正在查询网卡，尚未确认配置".into();
    }
    let r = native::read()?;
    if explicit_retry && !enabled {
        if let Some(l) = &mut l {
            l.restore_attempted = false;
            save_lease(Some(l))?;
        }
    }
    let decision = mimo_policy::plan(enabled, power, l.as_ref(), &r);
    match decision {
        Decision::Idle => update(
            power,
            l.as_ref(),
            Some(&r),
            "当前读数符合策略或无需改动".into(),
        ),
        Decision::Hold => update(
            power,
            l.as_ref(),
            Some(&r),
            "供电未知或有未确认操作，未自动重试".into(),
        ),
        Decision::Conflict => update(
            power,
            l.as_ref(),
            Some(&r),
            "驱动/网卡/原值已变化，保留外部配置和恢复记录".into(),
        ),
        Decision::Release => {
            save_lease(None)?;
            update(
                power,
                None,
                Some(&r),
                "原值或外部设置已保留，无需写入".into(),
            );
        }
        Decision::Apply => {
            // Intent may change while hardware was queried; never act on stale enable.
            if self::enabled()? != enabled || native::power() != power {
                return Ok(());
            }
            let mut next = Lease {
                before: r.clone(),
                uncertain: true,
                restore_attempted: false,
            };
            save_lease(Some(&next))?;
            match native::set(&r, &r.no_smps, Some(Power::Ac), || {
                if self::enabled()? {
                    Ok(())
                } else {
                    Err("策略已关闭".into())
                }
            }) {
                Ok(after) => {
                    next.uncertain = false;
                    save_lease(Some(&next))?;
                    update(
                        power,
                        Some(&next),
                        Some(&after),
                        "插电 No SMPS 已配置并回读；射频实效仍需验证".into(),
                    );
                }
                Err(e) => rollback(&mut next, power, &e)?,
            }
        }
        Decision::Restore => {
            let mut l = l.expect("restore has journal");
            if !stopping && (self::enabled()? != enabled || (enabled && native::power() != power)) {
                return Ok(());
            }
            l.restore_attempted = true;
            save_lease(Some(&l))?;
            match native::set(
                &r,
                &l.before.value,
                enabled.then_some(Power::Battery),
                || {
                    if stopping || self::enabled()? == enabled {
                        Ok(())
                    } else {
                        Err("策略已变化".into())
                    }
                },
            ) {
                Ok(after) => {
                    save_lease(None)?;
                    update(
                        power,
                        None,
                        Some(&after),
                        "原始 SMPS 设置已恢复并回读".into(),
                    );
                }
                Err(e) => {
                    let current = native::read().ok();
                    if current.as_ref().is_some_and(|v| {
                        v.id == l.before.id
                            && v.driver == l.before.driver
                            && v.value == l.before.value
                    }) {
                        // Configuration is restored but restart result is unknown.
                        update(
                            power,
                            Some(&l),
                            current.as_ref(),
                            format!("恢复值已写入但重启未确认：{e}"),
                        );
                    } else {
                        update(
                            power,
                            Some(&l),
                            current.as_ref(),
                            format!("恢复未确认：{e}；停止自动重试"),
                        );
                    }
                }
            }
        }
    }
    Ok(())
}
pub fn run(stop: &AtomicBool, restore_on_stop: &AtomicBool) {
    let mut previous = None;
    let mut stable = None;
    let mut since = Instant::now();
    while !stop.load(Ordering::Acquire) {
        let source = native::power();
        let generation = GENERATION.load(Ordering::Acquire);
        if stable != Some((source, generation)) {
            stable = Some((source, generation));
            since = Instant::now();
        }
        if since.elapsed() >= Duration::from_secs(3) && previous != stable {
            // No repeated disk or CIM reads on a stable power source. Read the
            // persisted intent only once per debounced transition or signal.
            // A concurrent short registry transaction may still be active;
            // defer this read without reporting false status.
            let intent = if let Some(_gate) = WRITE_GATE.try_lock() {
                let intent = enabled();
                if let Ok(value) = intent.as_ref() { STATUS.lock().enabled = *value; }
                Some(intent)
            } else { None };
            if let Some(intent) = intent {
                previous = stable;
                let retry = RETRY.swap(false, Ordering::AcqRel);
                let result = intent.and_then(|enabled| reconcile(source, enabled, retry, false));
                if let Err(e) = result {
                    update(source, lease().ok().flatten().as_ref(), None, e);
                }
            }
        }
        // No automatic retry loop, even when the NIC is missing. A resume,
        // power transition or explicit opt-in/retry is a new event.
        std::thread::sleep(Duration::from_millis(500));
    }
    // Explicit SCM stop (including installer upgrade/uninstall) restores an
    // owned override, not the opt-in preference. System shutdown does not
    // restart the wireless adapter. The installer refuses unresolved journal.
    if restore_on_stop.load(Ordering::Acquire) && lease().ok().flatten().is_some() {
        let p = native::power();
        if let Err(e) = reconcile(p, false, false, true) {
            update(p, lease().ok().flatten().as_ref(), None, e);
        }
    }
}
