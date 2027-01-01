//! Explicit, reversible long-term Windows protection switch.
//!
//! Writes only a fixed catalog of Microsoft Defender policy values and service
//! start types through the local HKLM registry, after saving the original raw
//! values. Tamper Protection and OS policy are never bypassed: if Windows
//! rejects or ignores a write, the readback reports it.
use super::{maintenance, win};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs, io,
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::PathBuf,
    sync::OnceLock,
};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{GetExitCodeProcess, WaitForSingleObject},
        UI::{
            Shell::{
                ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS,
                SHELLEXECUTEINFOW,
            },
            WindowsAndMessaging::SW_HIDE,
        },
    },
};
use winreg::{enums::*, RegKey, RegValue};

const POLICY_KEY: &str = r"SOFTWARE\Policies\Microsoft\Windows Defender";
const REALTIME_KEY: &str = r"SOFTWARE\Policies\Microsoft\Windows Defender\Real-Time Protection";
const SERVICES_ROOT: &str = r"SYSTEM\CurrentControlSet\Services";
const ANTIVIRUS_POLICY_VALUES: [&str; 2] = ["DisableAntiSpyware", "DisableAntiVirus"];
const REALTIME_POLICY_VALUES: [&str; 5] = [
    "DisableRealtimeMonitoring",
    "DisableBehaviorMonitoring",
    "DisableOnAccessProtection",
    "DisableScanOnRealtimeEnable",
    "DisableIOAVProtection",
];

struct ServiceTarget {
    name: &'static str,
    default_start: u32,
}

// WinDefend: Automatic; WdNisSvc and Sense: Manual on a default Windows install.
const SERVICE_TARGETS: [ServiceTarget; 3] = [
    ServiceTarget { name: "WinDefend", default_start: 2 },
    ServiceTarget { name: "WdNisSvc", default_start: 3 },
    ServiceTarget { name: "Sense", default_start: 3 },
];

const HELPER_FLAG: &str = "--openrevo-protection-switch";
const BACKUP_VERSION: u32 = 1;
const MAX_RECORD_BYTES: u64 = 512 * 1024;
const TAMPER_MESSAGE: &str = "Windows 篡改防护正在开启：系统会忽略策略或脚本对 Microsoft Defender 的关闭请求，本次未写入。请先在「Windows 安全中心 → 病毒和威胁防护 → 管理设置」手动关闭篡改防护，再回到本页重试。";

fn service_path(name: &str) -> String {
    format!(r"{SERVICES_ROOT}\{name}")
}

fn policy_targets() -> Vec<(String, String)> {
    let mut targets = Vec::with_capacity(ANTIVIRUS_POLICY_VALUES.len() + REALTIME_POLICY_VALUES.len());
    for name in ANTIVIRUS_POLICY_VALUES {
        targets.push((POLICY_KEY.to_owned(), name.to_owned()));
    }
    for name in REALTIME_POLICY_VALUES {
        targets.push((REALTIME_KEY.to_owned(), name.to_owned()));
    }
    targets
}

fn start_label(value: u32) -> &'static str {
    match value {
        0 => "引导",
        1 => "系统",
        2 => "自动",
        3 => "手动",
        4 => "禁用",
        _ => "未知",
    }
}

fn describe(path: &str, name: &str) -> String {
    if path == REALTIME_KEY {
        format!("实时保护策略 {name}")
    } else if path == POLICY_KEY {
        format!("防病毒策略 {name}")
    } else if let Some(service) = path.strip_prefix(SERVICES_ROOT) {
        format!("服务 {} 启动类型", service.trim_start_matches('\\'))
    } else {
        format!(r"HKLM\{path}\{name}")
    }
}

fn reg_error(action: &str, path: &str, name: &str, error: &dyn std::fmt::Display) -> String {
    format!(r"{action} HKLM\{path}\{name} 失败：{error}")
}

fn vtype_to_u32(vtype: &RegType) -> u32 {
    match vtype {
        REG_NONE => 0,
        REG_SZ => 1,
        REG_EXPAND_SZ => 2,
        REG_BINARY => 3,
        REG_DWORD => 4,
        REG_DWORD_BIG_ENDIAN => 5,
        REG_LINK => 6,
        REG_MULTI_SZ => 7,
        REG_RESOURCE_LIST => 8,
        REG_FULL_RESOURCE_DESCRIPTOR => 9,
        REG_RESOURCE_REQUIREMENTS_LIST => 10,
        REG_QWORD => 11,
    }
}

fn vtype_from_u32(value: u32) -> RegType {
    match value {
        0 => REG_NONE,
        1 => REG_SZ,
        2 => REG_EXPAND_SZ,
        3 => REG_BINARY,
        4 => REG_DWORD,
        5 => REG_DWORD_BIG_ENDIAN,
        6 => REG_LINK,
        7 => REG_MULTI_SZ,
        8 => REG_RESOURCE_LIST,
        9 => REG_FULL_RESOURCE_DESCRIPTOR,
        10 => REG_RESOURCE_REQUIREMENTS_LIST,
        11 => REG_QWORD,
        _ => REG_NONE,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct RawValue {
    bytes: Vec<u8>,
    vtype: u32,
}

impl RawValue {
    fn dword(value: u32) -> Self {
        Self {
            bytes: value.to_le_bytes().to_vec(),
            vtype: REG_DWORD as u32,
        }
    }

    fn as_dword(&self) -> Option<u32> {
        if self.vtype == REG_DWORD as u32 && self.bytes.len() == 4 {
            Some(u32::from_le_bytes(self.bytes.as_slice().try_into().ok()?))
        } else {
            None
        }
    }

    fn to_reg(&self) -> RegValue {
        RegValue {
            bytes: self.bytes.clone(),
            vtype: vtype_from_u32(self.vtype),
        }
    }
}

impl From<RegValue> for RawValue {
    fn from(value: RegValue) -> Self {
        let vtype = vtype_to_u32(&value.vtype);
        Self {
            bytes: value.bytes,
            vtype,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct BackupEntry {
    path: String,
    name: String,
    value: Option<RawValue>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Backup {
    version: u32,
    created_ms: u64,
    services_present: Vec<String>,
    entries: Vec<BackupEntry>,
}

fn validate_backup(backup: &Backup) -> Result<(), String> {
    if backup.version != BACKUP_VERSION {
        return Err("原值备份版本不受支持".into());
    }
    let mut expected: Vec<(String, String)> = policy_targets();
    let mut seen_services = BTreeSet::new();
    for service in &backup.services_present {
        if !SERVICE_TARGETS.iter().any(|target| target.name == service) || !seen_services.insert(service.as_str()) {
            return Err("原值备份包含未知的服务标识".into());
        }
        expected.push((service_path(service), "Start".to_owned()));
    }
    if backup.entries.len() != expected.len() {
        return Err("原值备份条目数量不匹配".into());
    }
    let mut seen = BTreeSet::new();
    for entry in &backup.entries {
        if !expected.iter().any(|(path, name)| path == &entry.path && name == &entry.name) {
            return Err("原值备份包含未登记的目标".into());
        }
        if !seen.insert((entry.path.as_str(), entry.name.as_str())) {
            return Err("原值备份包含重复目标".into());
        }
        if let Some(value) = &entry.value {
            if value.bytes.len() > 1024 || value.vtype > 11 {
                return Err("原值备份的数据超出限制或类型未知".into());
            }
        }
    }
    Ok(())
}

/// Registry surface used by the switch logic. Production always targets HKLM;
/// unit tests substitute an in-memory catalog to prove rollback and restore.
trait Registry {
    fn key_exists(&self, path: &str) -> bool;
    fn get_raw(&self, path: &str, name: &str) -> Result<Option<RawValue>, String>;
    fn set_raw(&mut self, path: &str, name: &str, value: &RawValue) -> Result<(), String>;
    fn delete_value(&mut self, path: &str, name: &str) -> Result<(), String>;
}

struct HklmRegistry;

impl Registry for HklmRegistry {
    fn key_exists(&self, path: &str) -> bool {
        RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(path).is_ok()
    }

    fn get_raw(&self, path: &str, name: &str) -> Result<Option<RawValue>, String> {
        let root = RegKey::predef(HKEY_LOCAL_MACHINE);
        let key = match root.open_subkey(path) {
            Ok(key) => key,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(reg_error("读取", path, name, &error)),
        };
        match key.get_raw_value(name) {
            Ok(value) => Ok(Some(RawValue::from(value))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(reg_error("读取", path, name, &error)),
        }
    }

    fn set_raw(&mut self, path: &str, name: &str, value: &RawValue) -> Result<(), String> {
        let root = RegKey::predef(HKEY_LOCAL_MACHINE);
        let (key, _) = root
            .create_subkey(path)
            .map_err(|error| reg_error("打开", path, name, &error))?;
        key.set_raw_value(name, &value.to_reg())
            .map_err(|error| reg_error("写入", path, name, &error))
    }

    fn delete_value(&mut self, path: &str, name: &str) -> Result<(), String> {
        let root = RegKey::predef(HKEY_LOCAL_MACHINE);
        let key = match root.open_subkey_with_flags(path, KEY_SET_VALUE) {
            Ok(key) => key,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(reg_error("打开", path, name, &error)),
        };
        match key.delete_value(name) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(reg_error("删除", path, name, &error)),
        }
    }
}

fn backup_path() -> win::Outcome<PathBuf> {
    Ok(win::state_dir()?.join("protection-switch-backup.json"))
}

fn result_path() -> win::Outcome<PathBuf> {
    Ok(win::state_dir()?.join("protection-switch-result.json"))
}

fn load_backup() -> Result<Option<Backup>, String> {
    let path = backup_path()?;
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("读取原值备份失败：{error}")),
    };
    if !meta.is_file() || !win::regular(&meta) {
        return Err("原值备份记录不是普通文件".into());
    }
    if meta.len() > MAX_RECORD_BYTES {
        return Err("原值备份记录超过大小限制".into());
    }
    let bytes = fs::read(&path).map_err(|error| format!("读取原值备份失败：{error}"))?;
    let backup: Backup = serde_json::from_slice(&bytes).map_err(|error| format!("原值备份格式错误：{error}"))?;
    validate_backup(&backup)?;
    Ok(Some(backup))
}

fn save_backup(backup: &Backup) -> Result<(), String> {
    validate_backup(backup)?;
    let path = backup_path()?;
    if let Ok(meta) = fs::symlink_metadata(&path) {
        if !meta.is_file() || !win::regular(&meta) {
            return Err("原值备份路径不是普通文件".into());
        }
    }
    let bytes = serde_json::to_vec(backup).map_err(|error| error.to_string())?;
    crate::system::config::persist_file(&path, &bytes).map_err(|error| format!("保存原值备份失败：{error}"))
}

fn snapshot(reg: &impl Registry, now_ms: u64) -> Result<Backup, String> {
    let mut entries = Vec::new();
    for (path, name) in policy_targets() {
        let value = reg.get_raw(&path, &name)?;
        entries.push(BackupEntry { path, name, value });
    }
    let mut services_present = Vec::new();
    for target in &SERVICE_TARGETS {
        let path = service_path(target.name);
        if reg.key_exists(&path) {
            services_present.push(target.name.to_owned());
            let value = reg.get_raw(&path, "Start")?;
            entries.push(BackupEntry { path, name: "Start".to_owned(), value });
        }
    }
    Ok(Backup {
        version: BACKUP_VERSION,
        created_ms: now_ms,
        services_present,
        entries,
    })
}

fn restore_entry(reg: &mut impl Registry, entry: &BackupEntry) -> Result<(), String> {
    match &entry.value {
        Some(original) => {
            reg.set_raw(&entry.path, &entry.name, original)?;
            match reg.get_raw(&entry.path, &entry.name)? {
                Some(actual) if &actual == original => Ok(()),
                _ => Err(format!("{} 回读值与备份不一致", describe(&entry.path, &entry.name))),
            }
        }
        None => {
            reg.delete_value(&entry.path, &entry.name)?;
            match reg.get_raw(&entry.path, &entry.name)? {
                None => Ok(()),
                Some(_) => Err(format!("{} 删除后仍回读到值", describe(&entry.path, &entry.name))),
            }
        }
    }
}

fn registry_matches_backup(reg: &impl Registry, backup: &Backup) -> bool {
    backup.entries.iter().all(|entry| {
        match (&entry.value, reg.get_raw(&entry.path, &entry.name)) {
            (Some(original), Ok(Some(current))) => &current == original,
            (None, Ok(None)) => true,
            _ => false,
        }
    })
}

#[derive(Debug)]
struct ApplyReport {
    changed: Vec<String>,
    warnings: Vec<String>,
}

fn rollback_writes(reg: &mut impl Registry, written: &[&BackupEntry]) -> Result<(), Vec<String>> {
    let mut problems = Vec::new();
    for entry in written.iter().rev() {
        if let Err(error) = restore_entry(reg, entry) {
            problems.push(error);
        }
    }
    if problems.is_empty() { Ok(()) } else { Err(problems) }
}

fn apply_targets(reg: &mut impl Registry, backup: &Backup) -> Result<ApplyReport, String> {
    let mut written: Vec<&BackupEntry> = Vec::new();
    let mut changed = Vec::new();
    let mut warnings = Vec::new();
    for (path, name) in policy_targets() {
        let desired = RawValue::dword(1);
        let write = reg.set_raw(&path, &name, &desired).and_then(|()| {
            match reg.get_raw(&path, &name)? {
                Some(actual) if actual == desired => Ok(()),
                _ => Err(format!(r"写入 HKLM\{path}\{name} 后回读不一致")),
            }
        });
        if let Err(error) = write {
            let rollback = rollback_writes(reg, &written);
            return Err(match rollback {
                Ok(()) => format!("{error}；已撤销本次已写入的项，未保留更改。"),
                Err(problems) => format!(
                    "{error}；部分回滚失败：{}。已保留原值备份，请使用「恢复 Windows 防护」重试。",
                    problems.join("；")
                ),
            });
        }
        if let Some(entry) = backup.entries.iter().find(|entry| entry.path == path && entry.name == name) {
            written.push(entry);
        }
        changed.push(format!("{} = 1", describe(&path, &name)));
    }
    for service in &backup.services_present {
        let path = service_path(service);
        let desired = RawValue::dword(4);
        match reg.set_raw(&path, "Start", &desired) {
            Ok(()) => match reg.get_raw(&path, "Start") {
                Ok(Some(actual)) if actual == desired => {
                    changed.push(format!("{} = 4（禁用）", describe(&path, "Start")));
                }
                Ok(Some(actual)) => warnings.push(format!(
                    "服务 {service} 启动类型写入后回读为 {}，可能被 Windows 保护机制忽略。",
                    actual.as_dword().map_or_else(|| "未知".to_owned(), |value| format!("{value}（{}）", start_label(value)))
                )),
                Ok(None) => warnings.push(format!(
                    "服务 {service} 启动类型写入后未回读到值，可能被 Windows 保护机制忽略。"
                )),
                Err(error) => warnings.push(format!("服务 {service} 启动类型写入后回读失败：{error}")),
            },
            Err(error) => warnings.push(format!("服务 {service} 启动类型未修改：{error}")),
        }
    }
    Ok(ApplyReport { changed, warnings })
}

#[derive(Debug)]
struct RestoreReport {
    changed: Vec<String>,
    fallback_used: bool,
}

fn restore_targets(reg: &mut impl Registry, backup: Option<&Backup>) -> Result<RestoreReport, String> {
    let mut changed = Vec::new();
    let mut errors = Vec::new();
    let fallback_used = backup.is_none();
    if let Some(backup) = backup {
        for entry in &backup.entries {
            if !reg.key_exists(&entry.path) {
                continue;
            }
            let current = match reg.get_raw(&entry.path, &entry.name) {
                Ok(value) => value,
                Err(error) => {
                    errors.push(error);
                    continue;
                }
            };
            if current == entry.value {
                continue;
            }
            match restore_entry(reg, entry) {
                Ok(()) => changed.push(match &entry.value {
                    Some(_) => format!("还原 {}", describe(&entry.path, &entry.name)),
                    None => format!("移除 {}", describe(&entry.path, &entry.name)),
                }),
                Err(error) => errors.push(error),
            }
        }
    } else {
        for (path, name) in policy_targets() {
            match reg.get_raw(&path, &name) {
                Ok(Some(value)) if value.as_dword() == Some(1) => {
                    match reg.delete_value(&path, &name).and_then(|()| match reg.get_raw(&path, &name) {
                        Ok(None) => Ok(()),
                        Ok(Some(_)) => Err(format!("移除 {} 后仍回读到值", describe(&path, &name))),
                        Err(error) => Err(error),
                    }) {
                        Ok(()) => changed.push(format!("移除 {}", describe(&path, &name))),
                        Err(error) => errors.push(error),
                    }
                }
                Ok(_) => {}
                Err(error) => errors.push(error),
            }
        }
        for target in &SERVICE_TARGETS {
            let path = service_path(target.name);
            if !reg.key_exists(&path) {
                continue;
            }
            match reg.get_raw(&path, "Start") {
                Ok(Some(value)) if value.as_dword() == Some(4) => {
                    let desired = RawValue::dword(target.default_start);
                    match reg.set_raw(&path, "Start", &desired).and_then(|()| match reg.get_raw(&path, "Start") {
                        Ok(Some(actual)) if actual == desired => Ok(()),
                        _ => Err(format!("还原服务 {} 启动类型后回读不一致", target.name)),
                    }) {
                        Ok(()) => changed.push(format!(
                            "还原服务 {} 启动类型为 {}（{}）",
                            target.name,
                            start_label(target.default_start),
                            target.default_start
                        )),
                        Err(error) => errors.push(error),
                    }
                }
                Ok(_) => {}
                Err(error) => errors.push(error),
            }
        }
    }
    if !errors.is_empty() {
        return Err(format!("还原未完成：{}", errors.join("；")));
    }
    Ok(RestoreReport { changed, fallback_used })
}

#[derive(Clone, Debug)]
struct Probe {
    available: bool,
    antivirus_enabled: Option<bool>,
    realtime_enabled: Option<bool>,
    tamper_protected: Option<bool>,
    windefend_running: Option<bool>,
    running_mode: Option<String>,
    error: Option<String>,
}

impl Default for Probe {
    fn default() -> Self {
        Self {
            available: false,
            antivirus_enabled: None,
            realtime_enabled: None,
            tamper_protected: None,
            windefend_running: None,
            running_mode: None,
            error: None,
        }
    }
}

fn probe_status() -> Probe {
    match maintenance::protection_probe() {
        Ok(value) => {
            let mut probe = Probe {
                available: value["available"].as_bool().unwrap_or(false),
                antivirus_enabled: value["antivirus_enabled"].as_bool(),
                realtime_enabled: value["realtime_enabled"].as_bool(),
                tamper_protected: value["tamper_protected"].as_bool(),
                windefend_running: value["windefend_running"].as_bool(),
                running_mode: value["running_mode"].as_str().filter(|mode| !mode.is_empty()).map(str::to_owned),
                error: value["error"].as_str().filter(|error| !error.is_empty()).map(str::to_owned),
            };
            if !probe.available && probe.error.is_none() {
                probe.error = Some("Microsoft Defender 状态未返回。".into());
            }
            probe
        }
        Err(error) => Probe { error: Some(error), ..Default::default() },
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ServiceState {
    pub name: String,
    pub exists: bool,
    pub start: Option<u32>,
    pub original_start: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SwitchState {
    pub supported: bool,
    pub elevated: bool,
    pub tamper_protected: Option<bool>,
    pub antivirus_enabled: Option<bool>,
    pub realtime_enabled: Option<bool>,
    pub windefend_running: Option<bool>,
    pub running_mode: Option<String>,
    pub policy_antivirus: bool,
    pub policy_realtime: bool,
    pub policy_configured: bool,
    pub services: Vec<ServiceState>,
    pub services_disabled: bool,
    pub managed: bool,
    pub backup_present: bool,
    pub backup_ms: Option<u64>,
    pub status: String,
    pub reboot_required: bool,
    pub problem: Option<String>,
    pub checked_ms: u64,
}

fn derive_state(
    reg: &impl Registry,
    backup: Option<&Backup>,
    probe: &Probe,
    elevated: bool,
    checked_ms: u64,
) -> SwitchState {
    let policy_antivirus = ANTIVIRUS_POLICY_VALUES.iter().all(|name| {
        reg.get_raw(POLICY_KEY, name).ok().flatten().and_then(|value| value.as_dword()) == Some(1)
    });
    let policy_realtime = REALTIME_POLICY_VALUES.iter().all(|name| {
        reg.get_raw(REALTIME_KEY, name).ok().flatten().and_then(|value| value.as_dword()) == Some(1)
    });
    let any_policy_written = policy_targets().iter().any(|(path, name)| {
        reg.get_raw(path, name).ok().flatten().and_then(|value| value.as_dword()) == Some(1)
    });
    let mut services = Vec::new();
    let mut any_exists = false;
    let mut any_service_disabled = false;
    let mut all_disabled = true;
    for target in &SERVICE_TARGETS {
        let path = service_path(target.name);
        let exists = reg.key_exists(&path);
        let start = if exists {
            reg.get_raw(&path, "Start").ok().flatten().and_then(|value| value.as_dword())
        } else {
            None
        };
        let original_start = backup
            .and_then(|backup| backup.entries.iter().find(|entry| entry.path == path && entry.name == "Start"))
            .and_then(|entry| entry.value.as_ref())
            .and_then(RawValue::as_dword);
        if exists {
            any_exists = true;
            if start == Some(4) {
                any_service_disabled = true;
            } else {
                all_disabled = false;
            }
        }
        services.push(ServiceState {
            name: target.name.to_owned(),
            exists,
            start,
            original_start,
        });
    }
    let services_disabled = any_exists && all_disabled;
    let policy_configured = policy_antivirus && policy_realtime;
    // A complete policy set without our backup is treated as externally managed
    // so a second restore never deletes pre-existing policy values.
    let managed = backup.is_some() || (!policy_configured && (any_policy_written || any_service_disabled));
    let realtime_off = probe.realtime_enabled == Some(false);
    let antivirus_off = probe.antivirus_enabled == Some(false);
    let status = if policy_configured {
        if realtime_off && antivirus_off {
            "disabled"
        } else if realtime_off {
            "realtime_off"
        } else {
            "pending_effect"
        }
    } else if managed {
        "partial"
    } else if realtime_off && antivirus_off {
        "external_off"
    } else if probe.available {
        "enabled"
    } else {
        "unknown"
    };
    let supported = probe.available || reg.key_exists(&service_path("WinDefend"));
    let reboot_required = policy_configured
        && (probe.windefend_running == Some(true) || probe.realtime_enabled != Some(false));
    SwitchState {
        supported,
        elevated,
        tamper_protected: probe.tamper_protected,
        antivirus_enabled: probe.antivirus_enabled,
        realtime_enabled: probe.realtime_enabled,
        windefend_running: probe.windefend_running,
        running_mode: probe.running_mode.clone(),
        policy_antivirus,
        policy_realtime,
        policy_configured,
        services,
        services_disabled,
        managed,
        backup_present: backup.is_some(),
        backup_ms: backup.map(|backup| backup.created_ms),
        status: status.to_owned(),
        reboot_required,
        problem: probe.error.clone(),
        checked_ms,
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SwitchAction {
    Disable,
    Restore,
}

impl SwitchAction {
    fn as_str(self) -> &'static str {
        match self {
            Self::Disable => "disable",
            Self::Restore => "restore",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SwitchOutcome {
    pub action: String,
    pub changed: Vec<String>,
    pub warnings: Vec<String>,
    pub verified: bool,
    pub reboot_required: bool,
    pub fallback_used: bool,
    pub state: SwitchState,
}

#[derive(Serialize, Deserialize)]
struct HelperReply {
    ok: bool,
    outcome: Option<SwitchOutcome>,
    error: Option<String>,
}

fn operation_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn disable() -> Result<SwitchOutcome, String> {
    let probe = probe_status();
    if probe.tamper_protected == Some(true) {
        return Err(TAMPER_MESSAGE.to_owned());
    }
    let existing = load_backup()?;
    let created_new = existing.is_none();
    let mut reg = HklmRegistry;
    let backup = match existing {
        Some(backup) => backup,
        None => {
            let backup = snapshot(&reg, super::now_ms())?;
            validate_backup(&backup)?;
            save_backup(&backup)?;
            backup
        }
    };
    let report = match apply_targets(&mut reg, &backup) {
        Ok(report) => report,
        Err(error) => {
            if created_new && registry_matches_backup(&reg, &backup) {
                if let Ok(path) = backup_path() {
                    let _ = fs::remove_file(path);
                }
            }
            return Err(error);
        }
    };
    let probe_after = probe_status();
    let state = derive_state(&reg, Some(&backup), &probe_after, true, super::now_ms());
    let mut warnings = report.warnings;
    if !probe_after.available {
        warnings.push("Defender 状态未返回，无法核对当前生效状态。".into());
    }
    Ok(SwitchOutcome {
        action: SwitchAction::Disable.as_str().to_owned(),
        verified: state.policy_antivirus && state.policy_realtime,
        changed: report.changed,
        warnings,
        reboot_required: state.reboot_required,
        fallback_used: false,
        state,
    })
}

fn restore() -> Result<SwitchOutcome, String> {
    let existing = load_backup()?;
    let mut reg = HklmRegistry;
    let report = restore_targets(&mut reg, existing.as_ref())?;
    let mut warnings = Vec::new();
    if existing.is_some() {
        if let Ok(path) = backup_path() {
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => warnings.push(format!("设置已还原，但原值备份记录未删除：{error}")),
            }
        }
    }
    let probe_after = probe_status();
    let state = derive_state(&reg, None, &probe_after, true, super::now_ms());
    if !probe_after.available {
        warnings.push("Defender 状态未返回，无法核对当前生效状态。".into());
    }
    let reboot_required = state.windefend_running == Some(false);
    Ok(SwitchOutcome {
        action: SwitchAction::Restore.as_str().to_owned(),
        verified: true,
        changed: report.changed,
        warnings,
        reboot_required,
        fallback_used: report.fallback_used,
        state,
    })
}

fn run_locked(action: SwitchAction) -> Result<SwitchOutcome, String> {
    match action {
        SwitchAction::Disable => disable(),
        SwitchAction::Restore => restore(),
    }
}

fn read_helper_reply() -> Result<HelperReply, String> {
    let path = result_path()?;
    let meta = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
    if !meta.is_file() || !win::regular(&meta) || meta.len() > MAX_RECORD_BYTES {
        return Err("管理员操作结果记录无效".into());
    }
    let bytes = fs::read(&path).map_err(|error| error.to_string())?;
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

fn write_helper_reply(reply: &HelperReply) -> Result<(), String> {
    let path = result_path()?;
    if let Ok(meta) = fs::symlink_metadata(&path) {
        if !meta.is_file() || !win::regular(&meta) {
            return Err("管理员操作结果路径不是普通文件".into());
        }
    }
    let bytes = serde_json::to_vec(reply).map_err(|error| error.to_string())?;
    crate::system::config::persist_file(&path, &bytes).map_err(|error| error.to_string())
}

fn run_via_helper(owner: usize, action: SwitchAction) -> Result<SwitchOutcome, String> {
    win::verify_account()?;
    if let Ok(path) = result_path() {
        let _ = fs::remove_file(path);
    }
    let exe = std::env::current_exe().map_err(win::error)?;
    let directory = exe.parent().ok_or("找不到 OpenRevo 的运行目录。")?;
    let file = win::wide(exe.as_os_str());
    let directory = win::wide(directory.as_os_str());
    let parameters = win::wide(format!("{HELPER_FLAG} {}", action.as_str()));
    let _apartment = win::Apartment::new()?;
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        hwnd: HWND(owner as _),
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        lpDirectory: PCWSTR(directory.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    if let Err(error) = unsafe { ShellExecuteExW(&mut info) } {
        if error.code() == ERROR_CANCELLED.to_hresult() {
            return Err("已取消 Windows 管理员确认，未修改 Windows 防护配置。".into());
        }
        return Err(format!("Windows 未启动管理员确认：{error}"));
    }
    if info.hProcess.is_invalid() {
        return Err("Windows 没有返回管理员进程，操作结果未确认。".into());
    }
    let raw = info.hProcess;
    let _child = unsafe { OwnedHandle::from_raw_handle(raw.0) };
    match unsafe { WaitForSingleObject(raw, 120_000) } {
        WAIT_OBJECT_0 => {}
        WAIT_TIMEOUT => return Err("等待管理员操作超时，结果未确认；请刷新本页核对实际状态。".into()),
        _ => return Err("未能核对管理员操作进程，结果未确认。".into()),
    }
    let mut code = 0u32;
    unsafe { GetExitCodeProcess(raw, &mut code) }.map_err(win::error)?;
    let reply = read_helper_reply();
    match reply {
        Ok(reply) if reply.ok => reply.outcome.ok_or_else(|| "管理员操作未返回结果。".into()),
        Ok(reply) => Err(reply.error.unwrap_or_else(|| "管理员操作失败。".into())),
        Err(error) => Err(format!("管理员操作未返回可读结果（退出码 {code}）：{error}。若 UAC 使用了其他管理员账户，请改用当前登录账户的管理员令牌。")),
    }
}

pub(super) fn read_state() -> win::Outcome<SwitchState> {
    win::verify_account()?;
    let elevated = win::current_elevated()?;
    let (backup, backup_problem) = match load_backup() {
        Ok(backup) => (backup, None),
        Err(error) => (None, Some(error)),
    };
    let probe = probe_status();
    let reg = HklmRegistry;
    let mut state = derive_state(&reg, backup.as_ref(), &probe, elevated, super::now_ms());
    if let Some(backup_problem) = backup_problem {
        state.problem = Some(match state.problem {
            Some(problem) => format!("{problem}；{backup_problem}"),
            None => backup_problem,
        });
    }
    Ok(state)
}

pub(super) fn execute(owner: usize, action: SwitchAction) -> Result<SwitchOutcome, String> {
    win::verify_account()?;
    let _guard = operation_lock()
        .try_lock()
        .ok_or("另一项 Windows 防护开关操作尚在执行，请稍后刷新。")?;
    if !win::current_elevated()? {
        if matches!(action, SwitchAction::Disable) && probe_status().tamper_protected == Some(true) {
            return Err(TAMPER_MESSAGE.to_owned());
        }
        return run_via_helper(owner, action);
    }
    run_locked(action)
}

/// Elevated self-helper entry, checked before Tauri starts. Accepts only the
/// fixed flag and one of two operation names; no registry path or command input.
pub(crate) fn helper_entry() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(OsStr::new(HELPER_FLAG)) {
        return None;
    }
    let operation = args.next();
    if args.next().is_some() {
        return Some(2);
    }
    let action = match operation.as_deref().and_then(|value| value.to_str()) {
        Some("disable") => SwitchAction::Disable,
        Some("restore") => SwitchAction::Restore,
        _ => return Some(2),
    };
    let result = (|| -> Result<SwitchOutcome, String> {
        win::verify_account()?;
        if !win::current_elevated()? {
            return Err("需要管理员权限才能修改 Windows 防护设置。".into());
        }
        let _guard = operation_lock()
            .try_lock()
            .ok_or("另一项 Windows 防护开关操作尚在执行，请稍后刷新。")?;
        run_locked(action)
    })();
    let reply = match result {
        Ok(outcome) => HelperReply {
            ok: true,
            outcome: Some(outcome),
            error: None,
        },
        Err(error) => HelperReply {
            ok: false,
            outcome: None,
            error: Some(error),
        },
    };
    let ok = reply.ok;
    let _ = write_helper_reply(&reply);
    Some(if ok { 0 } else { 2 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct MemoryRegistry {
        keys: BTreeMap<String, BTreeMap<String, RawValue>>,
        deny_set: BTreeSet<(String, String)>,
        ignore_set: bool,
    }

    impl MemoryRegistry {
        fn with_service(mut self, name: &str, start: u32) -> Self {
            self.keys.insert(service_path(name), BTreeMap::from([("Start".to_owned(), RawValue::dword(start))]));
            self
        }

        fn set(&mut self, path: &str, name: &str, value: u32) {
            self.keys.entry(path.to_owned()).or_default().insert(name.to_owned(), RawValue::dword(value));
        }

        fn dword(&self, path: &str, name: &str) -> Option<u32> {
            self.keys.get(path).and_then(|key| key.get(name)).and_then(RawValue::as_dword)
        }
    }

    impl Registry for MemoryRegistry {
        fn key_exists(&self, path: &str) -> bool {
            self.keys.contains_key(path)
        }

        fn get_raw(&self, path: &str, name: &str) -> Result<Option<RawValue>, String> {
            Ok(self.keys.get(path).and_then(|key| key.get(name)).cloned())
        }

        fn set_raw(&mut self, path: &str, name: &str, value: &RawValue) -> Result<(), String> {
            if self.deny_set.contains(&(path.to_owned(), name.to_owned())) {
                return Err(format!("模拟拒绝写入 {path}\\{name}"));
            }
            if self.ignore_set {
                return Ok(());
            }
            self.keys.entry(path.to_owned()).or_default().insert(name.to_owned(), value.clone());
            Ok(())
        }

        fn delete_value(&mut self, path: &str, name: &str) -> Result<(), String> {
            if let Some(key) = self.keys.get_mut(path) {
                key.remove(name);
            }
            Ok(())
        }
    }

    fn probe(av: Option<bool>, rt: Option<bool>) -> Probe {
        Probe {
            available: true,
            antivirus_enabled: av,
            realtime_enabled: rt,
            tamper_protected: Some(false),
            windefend_running: Some(true),
            running_mode: Some("Normal".into()),
            error: None,
        }
    }

    #[test]
    fn apply_and_restore_round_trip_restores_exact_original_values() {
        let mut reg = MemoryRegistry::default().with_service("WinDefend", 2).with_service("WdNisSvc", 3);
        reg.set(POLICY_KEY, "DisableAntiSpyware", 0);
        let backup = snapshot(&reg, 1234).unwrap();
        validate_backup(&backup).unwrap();
        assert_eq!(backup.services_present, vec!["WinDefend".to_owned(), "WdNisSvc".to_owned()]);
        assert!(backup.entries.contains(&BackupEntry {
            path: POLICY_KEY.to_owned(),
            name: "DisableAntiSpyware".to_owned(),
            value: Some(RawValue::dword(0)),
        }));

        let report = apply_targets(&mut reg, &backup).unwrap();
        assert!(report.warnings.is_empty());
        assert_eq!(report.changed.len(), 9);
        assert_eq!(reg.dword(POLICY_KEY, "DisableAntiSpyware"), Some(1));
        assert_eq!(reg.dword(POLICY_KEY, "DisableAntiVirus"), Some(1));
        for name in REALTIME_POLICY_VALUES {
            assert_eq!(reg.dword(REALTIME_KEY, name), Some(1));
        }
        assert_eq!(reg.dword(&service_path("WinDefend"), "Start"), Some(4));
        assert_eq!(reg.dword(&service_path("WdNisSvc"), "Start"), Some(4));

        let state = derive_state(&reg, Some(&backup), &probe(Some(false), Some(false)), true, 99);
        assert_eq!(state.status, "disabled");
        assert!(state.policy_configured);
        assert!(state.services_disabled);
        assert!(state.managed);
        assert!(state.backup_present);
        assert!(state.reboot_required);

        let restored = restore_targets(&mut reg, Some(&backup)).unwrap();
        assert!(!restored.fallback_used);
        assert_eq!(restored.changed.len(), 9);
        assert_eq!(reg.dword(POLICY_KEY, "DisableAntiSpyware"), Some(0));
        assert_eq!(reg.dword(POLICY_KEY, "DisableAntiVirus"), None);
        for name in REALTIME_POLICY_VALUES {
            assert_eq!(reg.dword(REALTIME_KEY, name), None);
        }
        assert_eq!(reg.dword(&service_path("WinDefend"), "Start"), Some(2));
        assert_eq!(reg.dword(&service_path("WdNisSvc"), "Start"), Some(3));
        let after = derive_state(&reg, None, &probe(Some(true), Some(true)), true, 100);
        assert_eq!(after.status, "enabled");
        assert!(!after.managed);
    }

    #[test]
    fn restore_without_backup_only_removes_managed_values_and_restores_default_starts() {
        let mut reg = MemoryRegistry::default().with_service("WinDefend", 4).with_service("WdNisSvc", 3).with_service("Sense", 3);
        for (path, name) in policy_targets() {
            reg.set(&path, &name, 1);
        }
        reg.set(REALTIME_KEY, "UnrelatedPolicy", 7);
        let restored = restore_targets(&mut reg, None).unwrap();
        assert!(restored.fallback_used);
        for (path, name) in policy_targets() {
            assert_eq!(reg.dword(&path, &name), None, "{name}");
        }
        assert_eq!(reg.dword(REALTIME_KEY, "UnrelatedPolicy"), Some(7));
        assert_eq!(reg.dword(&service_path("WinDefend"), "Start"), Some(2));
        assert_eq!(reg.dword(&service_path("WdNisSvc"), "Start"), Some(3));
        assert_eq!(reg.dword(&service_path("Sense"), "Start"), Some(3));
        assert!(restored.changed.iter().any(|item| item.contains("WinDefend")));
    }

    #[test]
    fn backup_validation_rejects_unknown_or_duplicate_registry_targets() {
        let reg = MemoryRegistry::default().with_service("WinDefend", 2);
        let mut backup = snapshot(&reg, 1).unwrap();
        validate_backup(&backup).unwrap();
        let mut evil = backup.clone();
        evil.entries[0].path = r"SOFTWARE\Evil".into();
        assert!(validate_backup(&evil).is_err());
        let mut duplicate = backup.clone();
        duplicate.entries.push(duplicate.entries[0].clone());
        assert!(validate_backup(&duplicate).is_err());
        let mut unknown_service = backup.clone();
        unknown_service.services_present.push("EvilSvc".into());
        assert!(validate_backup(&unknown_service).is_err());
        backup.version = 2;
        assert!(validate_backup(&backup).is_err());
    }

    #[test]
    fn policy_write_failure_rolls_back_earlier_writes() {
        let mut reg = MemoryRegistry::default().with_service("WinDefend", 2);
        reg.set(POLICY_KEY, "DisableAntiSpyware", 0);
        let backup = snapshot(&reg, 1).unwrap();
        reg.deny_set.insert((REALTIME_KEY.to_owned(), "DisableIOAVProtection".to_owned()));
        let error = apply_targets(&mut reg, &backup).unwrap_err();
        assert!(error.contains("已撤销本次已写入的项"), "{error}");
        assert_eq!(reg.dword(POLICY_KEY, "DisableAntiSpyware"), Some(0));
        assert_eq!(reg.dword(POLICY_KEY, "DisableAntiVirus"), None);
        assert_eq!(reg.dword(REALTIME_KEY, "DisableRealtimeMonitoring"), None);
        assert_eq!(reg.dword(REALTIME_KEY, "DisableOnAccessProtection"), None);
        assert_eq!(reg.dword(&service_path("WinDefend"), "Start"), Some(2));
        assert!(registry_matches_backup(&reg, &backup));
    }

    #[test]
    fn ignored_writes_fail_readback_and_roll_back() {
        let mut reg = MemoryRegistry::default().with_service("WinDefend", 2);
        let backup = snapshot(&reg, 1).unwrap();
        reg.ignore_set = true;
        let error = apply_targets(&mut reg, &backup).unwrap_err();
        assert!(error.contains("回读不一致"), "{error}");
        assert!(registry_matches_backup(&reg, &backup));
    }

    #[test]
    fn service_write_failure_is_a_warning_and_policy_stays() {
        let mut reg = MemoryRegistry::default().with_service("WinDefend", 2).with_service("WdNisSvc", 3);
        let backup = snapshot(&reg, 1).unwrap();
        reg.deny_set.insert((service_path("WinDefend"), "Start".to_owned()));
        let report = apply_targets(&mut reg, &backup).unwrap();
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].contains("WinDefend"), "{:?}", report.warnings);
        assert_eq!(reg.dword(&service_path("WinDefend"), "Start"), Some(2));
        assert_eq!(reg.dword(&service_path("WdNisSvc"), "Start"), Some(4));
        assert_eq!(reg.dword(POLICY_KEY, "DisableAntiVirus"), Some(1));
        let state = derive_state(&reg, Some(&backup), &probe(Some(false), Some(false)), true, 2);
        assert!(state.policy_configured);
        assert!(!state.services_disabled);
        assert_eq!(state.status, "disabled");
        assert!(state.reboot_required);
    }

    #[test]
    fn preexisting_complete_policy_without_backup_is_not_treated_as_managed() {
        let mut reg = MemoryRegistry::default().with_service("WinDefend", 2);
        for (path, name) in policy_targets() {
            reg.set(&path, &name, 1);
        }
        let state = derive_state(&reg, None, &probe(Some(false), Some(false)), false, 0);
        assert_eq!(state.status, "disabled");
        assert!(!state.managed);
        assert!(!state.backup_present);
    }

    #[test]
    #[ignore = "reads real Windows Defender state and HKLM policies; no writes"]
    fn manager_live_read_protection_switch_state() {
        let state = read_state().expect("live protection switch state");
        assert!(state.supported, "WinDefend should be present on this fixture");
        assert!(!state.policy_configured || state.policy_antivirus && state.policy_realtime);
        eprintln!("status={} av={:?} rt={:?} tamper={:?} windefend_running={:?} policy={}/{} services={:?} problem={:?}", state.status, state.antivirus_enabled, state.realtime_enabled, state.tamper_protected, state.windefend_running, state.policy_antivirus, state.policy_realtime, state.services.iter().map(|s| (s.name.clone(), s.exists, s.start, s.original_start)).collect::<Vec<_>>(), state.problem);
    }

    #[test]
    fn status_distinguishes_partial_realtime_only_and_external_states() {
        let mut reg = MemoryRegistry::default().with_service("WinDefend", 2);
        let backup = snapshot(&reg, 1).unwrap();
        apply_targets(&mut reg, &backup).unwrap();
        assert_eq!(derive_state(&reg, Some(&backup), &probe(Some(false), Some(false)), true, 0).status, "disabled");
        assert_eq!(derive_state(&reg, Some(&backup), &probe(Some(true), Some(false)), true, 0).status, "realtime_off");
        let pending = derive_state(&reg, Some(&backup), &probe(Some(true), Some(true)), true, 0);
        assert_eq!(pending.status, "pending_effect");
        assert!(pending.reboot_required);

        let mut partial = MemoryRegistry::default().with_service("WinDefend", 2);
        partial.set(POLICY_KEY, "DisableAntiSpyware", 1);
        let state = derive_state(&partial, None, &probe(Some(true), Some(true)), false, 0);
        assert_eq!(state.status, "partial");
        assert!(state.managed);
        assert!(!state.policy_antivirus);

        let untouched = MemoryRegistry::default().with_service("WinDefend", 2);
        let off = derive_state(&untouched, None, &probe(Some(false), Some(false)), false, 0);
        assert_eq!(off.status, "external_off");
        assert!(!off.managed);
        let enabled = derive_state(&untouched, None, &probe(Some(true), Some(true)), false, 0);
        assert_eq!(enabled.status, "enabled");
        let missing = derive_state(&untouched, None, &Probe { available: false, error: Some("unavailable".into()), ..Default::default() }, false, 0);
        assert_eq!(missing.status, "unknown");
        assert_eq!(missing.problem.as_deref(), Some("unavailable"));
        assert!(missing.supported);
    }
}
