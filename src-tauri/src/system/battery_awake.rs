//! A finite, explicitly requested battery idle-timeout lease. No repeated
//! renewal, changes to other settings, or switch to a different power plan.
use super::cpu_policy_win::{active_plan_guid, parse_guid};
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};
use windows::{
    core::GUID,
    Win32::{
        Foundation::{ERROR_SUCCESS, WIN32_ERROR},
        System::{
            Power::{PowerReadDCValueIndex, PowerSetActiveScheme, PowerWriteDCValueIndex},
            Registry::HKEY,
            SystemInformation::GetTickCount,
        },
        UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
    },
};

const SLEEP: GUID = GUID::from_u128(0x238c9fa8_0aad_41ed_83f4_97be242c8f20);
const IDLE: GUID = GUID::from_u128(0x29f6c1db_86da_48c5_9fdb_f2b67b1f44da);
const MAX_START_IDLE: u32 = 300;
const BUFFER: u32 = 300;
const MAX_FINITE: u32 = 1440 * 60 + MAX_START_IDLE + BUFFER;
const MAX_RECORD: u64 = 4096;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Change {
    plan: String,
    original: u32,
    applied: u32,
    restoring: bool,
}

trait Scheme {
    fn active(&self) -> Result<String, String>;
    fn read(&self, plan: &str) -> Result<u32, String>;
    fn write(&self, plan: &str, seconds: u32) -> Result<(), String>;
    fn refresh_if_active(&self, plan: &str) -> Result<(), String>;
}

struct Windows;

fn checked(code: WIN32_ERROR, action: &str) -> Result<(), String> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("{action}：Windows 错误 {}", code.0))
    }
}

impl Scheme for Windows {
    fn active(&self) -> Result<String, String> {
        active_plan_guid().map(|(_, id)| id)
    }
    fn read(&self, id: &str) -> Result<u32, String> {
        let plan = parse_guid(id)?;
        let mut seconds = 0;
        checked(
            unsafe {
                WIN32_ERROR(PowerReadDCValueIndex(
                    HKEY::default(),
                    Some(&plan),
                    Some(&SLEEP),
                    Some(&IDLE),
                    &mut seconds,
                ))
            },
            "读取电池空闲睡眠时限",
        )?;
        Ok(seconds)
    }
    fn write(&self, id: &str, seconds: u32) -> Result<(), String> {
        let plan = parse_guid(id)?;
        checked(
            unsafe {
                WIN32_ERROR(PowerWriteDCValueIndex(
                    HKEY::default(),
                    &plan,
                    Some(&SLEEP),
                    Some(&IDLE),
                    seconds,
                ))
            },
            "写入电池空闲睡眠时限",
        )
    }
    fn refresh_if_active(&self, id: &str) -> Result<(), String> {
        let (plan, actual) = active_plan_guid()?;
        if actual == id {
            checked(
                unsafe { PowerSetActiveScheme(HKEY::default(), Some(&plan)) },
                "刷新原电源计划",
            )?;
        }
        Ok(())
    }
}

fn idle_seconds() -> Result<u32, String> {
    let mut input = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    if !unsafe { GetLastInputInfo(&mut input) }.as_bool() {
        return Err("Windows 未返回当前会话的空闲计时。".into());
    }
    let ms = unsafe { GetTickCount() }.wrapping_sub(input.dwTime);
    // Round up, counting existing idle instead of assuming zero.
    Ok(ms.div_ceil(1000))
}

fn past_timeout(minutes: u16, idle: u32) -> Result<u32, String> {
    if !(1..=1440).contains(&minutes) || idle > MAX_START_IDLE {
        return Err("电池任务需设定 1–1440 分钟，并在当前桌面有近期操作后开启。".into());
    }
    Ok(u32::from(minutes) * 60 + idle + BUFFER)
}

fn read_record(path: &Path) -> Result<Option<Change>, String> {
    let details = match fs::symlink_metadata(path) {
        Ok(value) => value,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("读取保活恢复记录：{e}")),
    };
    if !details.is_file() || details.file_type().is_symlink() || details.len() > MAX_RECORD {
        return Err("保活恢复记录异常，未修改电源设置。".into());
    }
    let bytes = fs::read(path).map_err(|e| format!("读取保活恢复记录：{e}"))?;
    let record: Change =
        serde_json::from_slice(&bytes).map_err(|e| format!("保活恢复记录格式：{e}"))?;
    parse_guid(&record.plan)?;
    if !(1..=MAX_FINITE).contains(&record.applied) || record.original == record.applied {
        return Err("保活恢复记录时限异常，未修改电源设置。".into());
    }
    Ok(Some(record))
}

fn save_record(path: &Path, record: &Change) -> Result<(), String> {
    let bytes = serde_json::to_vec(record).map_err(|e| e.to_string())?;
    super::config::persist_file(path, &bytes).map_err(|e| format!("保存保活恢复记录：{e}"))
}

fn recover_with(os: &impl Scheme, path: &Path) -> Result<(), String> {
    let Some(mut record) = read_record(path)? else {
        return Ok(());
    };
    let actual = os.read(&record.plan)?;
    if actual == record.applied {
        record.restoring = true;
        save_record(path, &record)?;
        if os.read(&record.plan)? == record.applied {
            os.write(&record.plan, record.original)?;
        }
    }
    let actual = os.read(&record.plan)?;
    if record.restoring && actual == record.applied {
        return Err("Windows 未确认原电池睡眠时限已写回。".into());
    }
    if record.restoring && actual == record.original {
        os.refresh_if_active(&record.plan)?;
    }
    // An external value is not ours to restore. A read/write failure above
    // keeps the record for the next attempt instead of claiming recovery.
    fs::remove_file(path).map_err(|e| format!("清理保活恢复记录：{e}"))
}

fn begin_with(os: &impl Scheme, path: &Path, finite: u32) -> Result<Change, String> {
    recover_with(os, path)?;
    let plan = os.active()?;
    let original = os.read(&plan)?;
    // Do not shorten an already sufficient finite timeout. A baseline of
    // Never is restored only by respecting what was actually read.
    let applied = original.checked_sub(finite).map_or(finite, |_| original);
    let record = Change {
        plan,
        original,
        applied,
        restoring: false,
    };
    if original != applied {
        save_record(path, &record)?;
        let ready = os.active().and_then(|active| {
            if active != record.plan {
                return Ok(false);
            }
            os.read(&record.plan).map(|value| value == original)
        });
        if !matches!(ready, Ok(true)) {
            fs::remove_file(path).map_err(|e| format!("清理未应用的恢复记录：{e}"))?;
            return Err(ready
                .err()
                .unwrap_or_else(|| "电源计划或设置刚刚改变，未覆盖。".into()));
        }
        let result = (|| -> Result<(), String> {
            os.write(&record.plan, applied)?;
            os.refresh_if_active(&record.plan)?;
            if os.active()? != record.plan || os.read(&record.plan)? != applied {
                return Err("Windows 未确认任务时限仍在当前计划中。".into());
            }
            Ok(())
        })();
        if let Err(error) = result {
            return match recover_with(os, path) {
                Ok(()) => Err(error),
                Err(recovery) => Err(format!("{error}；原设置恢复待处理：{recovery}")),
            };
        }
    } else if os.active()? != record.plan || os.read(&record.plan)? != applied {
        return Err("电源计划或设置刚刚改变，未确认电池会话。".into());
    }
    Ok(record)
}

pub(super) fn recover(path: &Path) -> Result<(), String> {
    recover_with(&Windows, path)
}
pub(super) fn begin(path: &Path, minutes: u16) -> Result<Change, String> {
    begin_with(&Windows, path, past_timeout(minutes, idle_seconds()?)?)
}
pub(super) fn still_applied(record: &Change) -> bool {
    Windows.active().is_ok_and(|p| p == record.plan)
        && Windows
            .read(&record.plan)
            .is_ok_and(|v| v == record.applied)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    const PLAN: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
    const OTHER: &str = "00000000-0000-0000-0000-000000000001";
    struct Fake {
        value: Cell<u32>,
        active: RefCell<String>,
        applied: Cell<u8>,
        skip_write: Cell<bool>,
    }
    impl Scheme for Fake {
        fn active(&self) -> Result<String, String> {
            Ok(self.active.borrow().clone())
        }
        fn read(&self, plan: &str) -> Result<u32, String> {
            assert_eq!(plan, PLAN);
            Ok(self.value.get())
        }
        fn write(&self, plan: &str, seconds: u32) -> Result<(), String> {
            assert_eq!(plan, PLAN);
            if !self.skip_write.get() {
                self.value.set(seconds);
            }
            Ok(())
        }
        fn refresh_if_active(&self, plan: &str) -> Result<(), String> {
            if self.active()? == plan {
                self.applied.set(self.applied.get() + 1);
            }
            Ok(())
        }
    }
    #[test]
    fn battery_awake_uses_a_finite_idle_budget_including_existing_idle() {
        assert_eq!(past_timeout(120, 10).unwrap(), 7510);
        assert!(past_timeout(0, 0).is_err());
        assert!(past_timeout(1441, 0).is_err());
        assert!(past_timeout(1, 301).is_err());
    }
    #[test]
    fn battery_awake_recovers_exact_value_without_overwriting_external_edits_or_switching_plan() {
        let path = std::env::temp_dir().join(format!(
            "openrevo-battery-awake-{}.json",
            std::process::id()
        ));
        assert!(!path.exists());
        let os = Fake {
            value: Cell::new(600),
            active: RefCell::new(PLAN.into()),
            applied: Cell::new(0),
            skip_write: Cell::new(false),
        };
        begin_with(&os, &path, 7500).unwrap();
        assert_eq!(os.value.get(), 7500);
        assert!(path.exists());
        recover_with(&os, &path).unwrap();
        assert_eq!(os.value.get(), 600);
        assert!(!path.exists());
        begin_with(&os, &path, 7500).unwrap();
        os.value.set(1234);
        recover_with(&os, &path).unwrap();
        assert_eq!(os.value.get(), 1234);
        begin_with(&os, &path, 7500).unwrap();
        let refresh = os.applied.get();
        *os.active.borrow_mut() = OTHER.into();
        recover_with(&os, &path).unwrap();
        assert_eq!(os.value.get(), 1234);
        assert_eq!(os.active().unwrap(), OTHER);
        assert_eq!(os.applied.get(), refresh);
        assert!(!path.exists());
    }
    #[test]
    fn battery_awake_keeps_recovery_until_the_original_is_confirmed() {
        let path = std::env::temp_dir().join(format!(
            "openrevo-battery-restore-{}.json",
            std::process::id()
        ));
        assert!(!path.exists());
        let os = Fake {
            value: Cell::new(0),
            active: RefCell::new(PLAN.into()),
            applied: Cell::new(0),
            skip_write: Cell::new(false),
        };
        begin_with(&os, &path, 7500).unwrap();
        assert_eq!(os.value.get(), 7500);
        os.skip_write.set(true);
        assert!(recover_with(&os, &path).is_err());
        assert!(read_record(&path).unwrap().unwrap().restoring);
        os.skip_write.set(false);
        recover_with(&os, &path).unwrap();
        assert_eq!(os.value.get(), 0);
        assert!(!path.exists());
    }
    #[test]
    #[ignore = "requires a normal desktop token; performs a short, reversible native battery idle write"]
    fn battery_awake_live_readback() {
        let path = std::env::temp_dir().join(format!(
            "openrevo-battery-awake-live-{}.json",
            std::process::id()
        ));
        assert!(!path.exists());
        let plan = Windows.active().unwrap();
        let previous = Windows.read(&plan).unwrap();
        println!("active plan={plan}; baseline={previous}");
        let result = begin_with(&Windows, &path, 7500);
        let during = Windows.read(&plan);
        let restore = recover(&path);
        let after = Windows.read(&plan).unwrap();
        let applied = result.unwrap();
        restore.unwrap();
        assert_eq!(during.unwrap(), applied.applied);
        assert_eq!(previous, after);
        assert_eq!(Windows.active().unwrap(), plan);
        assert!(!path.exists());
        println!(
            "battery idle seconds: before={previous}, session={}, restored={after}",
            applied.applied
        );
    }
}
