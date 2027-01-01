// Windows NetAdapterCim provider + documented advanced-property registry storage.
// No PowerShell, subprocesses, arbitrary registry paths or inputs from the UI.
use super::mimo_policy::{Power, Reading};
use std::{mem::ManuallyDrop, ptr::null_mut};
use windows::core::{w, BSTR, PCWSTR, VARIANT};
use windows::Win32::System::{
    Com::{
        CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
        RPC_C_IMP_LEVEL_IMPERSONATE, SAFEARRAY,
    },
    Ole::{
        SafeArrayAccessData, SafeArrayGetDim, SafeArrayGetLBound, SafeArrayGetUBound,
        SafeArrayUnaccessData,
    },
    Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
    Variant::{VT_ARRAY, VT_BSTR},
    Wmi::{
        IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator, WBEM_FLAG_FORWARD_ONLY,
        WBEM_FLAG_RETURN_IMMEDIATELY,
    },
};
use winreg::{
    enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_SZ},
    RegKey,
};

const CLASS: &str =
    r"SYSTEM\CurrentControlSet\Control\Class\{4d36e972-e325-11ce-bfc1-08002be10318}";
const NAME: &str = "Intel(R) Wi-Fi 6E AX210 160MHz";
const VERSION: &str = "24.90.0.3";
const PROPERTY: &str = "MIMOPowerSaveMode";

pub fn power() -> Power {
    let mut s = SYSTEM_POWER_STATUS::default();
    match unsafe { GetSystemPowerStatus(&mut s) }.map(|()| s.ACLineStatus) {
        Ok(1) => Power::Ac,
        Ok(0) => Power::Battery,
        _ => Power::Unknown,
    }
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

// COM initialized and torn down on the calling service worker only.
struct Com;
impl Com {
    fn begin() -> Result<Self, String> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .map_err(err)?;
        }
        Ok(Self)
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

fn services() -> Result<IWbemServices, String> {
    unsafe {
        let loc: IWbemLocator =
            CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).map_err(err)?;
        let s = loc
            .ConnectServer(
                &BSTR::from(r"root\StandardCimv2"),
                &BSTR::new(),
                &BSTR::new(),
                &BSTR::new(),
                0,
                &BSTR::new(),
                None,
            )
            .map_err(err)?;
        CoSetProxyBlanket(
            &s,
            10,
            0,
            None,
            RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
        .map_err(err)?;
        Ok(s)
    }
}
fn get(obj: &IWbemClassObject, field: PCWSTR) -> Result<VARIANT, String> {
    let mut v = VARIANT::default();
    unsafe {
        obj.Get(field, 0, &mut v, None, None).map_err(err)?;
    }
    Ok(v)
}
fn string(obj: &IWbemClassObject, field: PCWSTR) -> Result<String, String> {
    BSTR::try_from(&get(obj, field)?)
        .map(|v| v.to_string())
        .map_err(err)
}
fn strings(obj: &IWbemClassObject, field: PCWSTR) -> Result<Vec<String>, String> {
    let v = get(obj, field)?;
    unsafe {
        let raw = &v.as_raw().Anonymous.Anonymous;
        if raw.vt != (VT_ARRAY.0 | VT_BSTR.0) {
            return Err("SMPS enum is not a BSTR array".into());
        }
        let sa = raw.Anonymous.parray as *mut SAFEARRAY;
        if sa.is_null() || SafeArrayGetDim(sa) != 1 {
            return Err("SMPS enum unavailable".into());
        }
        let lo = SafeArrayGetLBound(sa, 1).map_err(err)?;
        let hi = SafeArrayGetUBound(sa, 1).map_err(err)?;
        if !(1..=16).contains(&(hi as i64 - lo as i64 + 1)) {
            return Err("SMPS enum size invalid".into());
        }
        let mut data = null_mut();
        SafeArrayAccessData(sa, &mut data).map_err(err)?;
        let out = std::slice::from_raw_parts(data.cast::<*const u16>(), (hi - lo + 1) as usize)
            .iter()
            .map(|&p| ManuallyDrop::new(BSTR::from_raw(p)).to_string())
            .collect();
        SafeArrayUnaccessData(sa).map_err(err)?;
        Ok(out)
    }
}
fn query(s: &IWbemServices, text: &str) -> Result<Vec<IWbemClassObject>, String> {
    let e = unsafe {
        s.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from(text),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )
        .map_err(err)?
    };
    let mut out = Vec::new();
    loop {
        let mut result = [None];
        let mut count = 0;
        unsafe {
            e.Next(5000, &mut result, &mut count).ok().map_err(err)?;
        }
        if count == 0 {
            return Ok(out);
        }
        out.push(result[0].take().ok_or("CIM object unavailable")?);
        if out.len() > 32 {
            return Err("Too many CIM matches".into());
        }
    }
}

fn guid(value: &str) -> Option<String> {
    let v = value.trim_matches(['{', '}']).to_ascii_lowercase();
    (v.len() == 36
        && v.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        }))
    .then_some(v)
}
struct Target {
    reading: Reading,
    adapter_path: String,
    registry_key: String,
}

fn read_target(s: &IWbemServices) -> Result<Target, String> {
    let adapters = query(s, "SELECT * FROM MSFT_NetAdapter WHERE InterfaceDescription = 'Intel(R) Wi-Fi 6E AX210 160MHz'")?;
    if adapters.len() != 1 {
        return Err("未找到唯一 Intel AX210".into());
    }
    let a = &adapters[0];
    if !bool::try_from(&get(a, w!("HardwareInterface"))?).unwrap_or(false)
        || !string(a, w!("PnPDeviceID"))?
            .to_ascii_uppercase()
            .starts_with(r"PCI\VEN_8086&DEV_2725&")
        || string(a, w!("DriverVersionString"))? != VERSION
        || u32::try_from(&get(a, w!("InterfaceAdminStatus"))?).ok() != Some(1)
    {
        return Err("AX210 硬件、驱动版本或启用状态不匹配".into());
    }
    let id = guid(&string(a, w!("InterfaceGuid"))?).ok_or("AX210 接口 ID 缺失或无效")?;
    let adapter_path = string(a, w!("__RELPATH"))?;
    if adapter_path.is_empty() {
        return Err("AX210 CIM 实例路径缺失".into());
    }
    let p = query(s, "SELECT * FROM MSFT_NetAdapterAdvancedPropertySettingData WHERE InterfaceDescription = 'Intel(R) Wi-Fi 6E AX210 160MHz' AND RegistryKeyword = 'MIMOPowerSaveMode'")?;
    if p.len() != 1 {
        return Err("SMPS 属性非唯一或不可用".into());
    }
    let p = &p[0];
    if string(p, w!("Name"))? != string(a, w!("Name"))?
        || string(p, w!("RegistryKeyword"))? != PROPERTY
        || u32::try_from(&get(p, w!("RegistryDataType"))?).ok() != Some(1)
        || u32::try_from(&get(p, w!("DisplayParameterType"))?).ok() != Some(5)
    {
        return Err("SMPS 属性类型或接口不匹配".into());
    }
    let values = strings(p, w!("ValidRegistryValues"))?;
    let labels = strings(p, w!("ValidDisplayValues"))?;
    let current = strings(p, w!("RegistryValue"))?;
    let mut sorted = values.clone();
    sorted.sort();
    if sorted != ["0", "1", "2", "3"]
        || labels.len() != 4
        || current.len() != 1
        || !values.contains(&current[0])
    {
        return Err("SMPS 枚举合同发生变化".into());
    }
    let off: Vec<_> = labels
        .iter()
        .zip(values.iter())
        .filter(|(label, _)| {
            label.as_str().eq_ignore_ascii_case("No SMPS") || label.as_str() == "无 SMPS"
        })
        .collect();
    if off.len() != 1 || off[0].1 != "3" {
        return Err("No SMPS 枚举未确认".into());
    }
    let class = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(CLASS)
        .map_err(err)?;
    let mut keys = Vec::new();
    for entry in class.enum_keys() {
        let k = entry.map_err(err)?;
        if k.len() != 4 || !k.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let key = class.open_subkey(&k).map_err(err)?;
        if guid(
            &key.get_value::<String, _>("NetCfgInstanceId")
                .unwrap_or_default(),
        )
        .as_deref()
            == Some(id.as_str())
        {
            if key.get_value::<String, _>("DriverDesc").unwrap_or_default() != NAME
                || key
                    .get_value::<String, _>("DriverVersion")
                    .unwrap_or_default()
                    != VERSION
            {
                return Err("网卡注册表身份与 CIM 不一致".into());
            }
            let old = key.get_raw_value(PROPERTY).map_err(err)?;
            if old.vtype != REG_SZ
                || key.get_value::<String, _>(PROPERTY).map_err(err)? != current[0]
            {
                return Err("SMPS 注册表与 CIM 读数不一致".into());
            }
            keys.push(format!("{CLASS}\\{k}"));
        }
    }
    if keys.len() != 1 {
        return Err("网卡驱动注册表实例非唯一".into());
    }
    Ok(Target {
        reading: Reading {
            id,
            driver: VERSION.into(),
            value: current[0].clone(),
            no_smps: "3".into(),
        },
        adapter_path,
        registry_key: keys.remove(0),
    })
}
pub fn read() -> Result<Reading, String> {
    let _com = Com::begin()?;
    let s = services()?;
    Ok(read_target(&s)?.reading)
}

// Narrow CAS: only a previously observed 0..3 value on the verified instance.
// Microsoft documents the advanced property as REG_SZ. Restart exactly the
// matching adapter through the official MSFT_NetAdapter Restart method.
pub fn set(
    expected: &Reading,
    desired: &str,
    source: Option<Power>,
    guard: impl FnOnce() -> Result<(), String>,
) -> Result<Reading, String> {
    if !matches!(desired, "0" | "1" | "2" | "3") {
        return Err("SMPS value invalid".into());
    }
    let _com = Com::begin()?;
    let s = services()?;
    let t = read_target(&s)?;
    if &t.reading != expected || source.is_some_and(|p| power() != p) {
        return Err("网卡或供电状态已变化".into());
    }
    if expected.value == desired {
        return Ok(t.reading);
    }
    let gate = super::mimo_service::WRITE_GATE.lock();
    guard()?;
    if source.is_some_and(|p| power() != p) {
        return Err("供电状态已变化".into());
    }
    let key = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(&t.registry_key, KEY_READ | KEY_SET_VALUE)
        .map_err(err)?;
    if guid(
        &key.get_value::<String, _>("NetCfgInstanceId")
            .map_err(err)?,
    )
    .as_deref()
        != Some(expected.id.as_str())
        || key.get_value::<String, _>("DriverVersion").map_err(err)? != expected.driver
        || key.get_raw_value(PROPERTY).map_err(err)?.vtype != REG_SZ
        || key.get_value::<String, _>(PROPERTY).map_err(err)? != expected.value
    {
        return Err("SMPS 写入前状态已变化".into());
    }
    key.set_value(PROPERTY, &desired).map_err(err)?;
    drop(gate);
    // A failed provider call leaves a possibly changed persistent value;
    // the caller reconciles by reading before one bounded rollback attempt.
    let mut call = None;
    let unknown = |e: String| format!("restart-unconfirmed: {e}");
    unsafe {
        s.ExecMethod(
            &BSTR::from(&t.adapter_path),
            &BSTR::from("Restart"),
            WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
            None::<&IWbemClassObject>,
            None,
            Some(&mut call),
        )
        .map_err(|e| unknown(err(e)))?;
    }
    let response = unsafe {
        call.ok_or_else(|| unknown("无回执".into()))?
            .GetResultObject(12_000)
    }
    .map_err(|e| unknown(err(e)))?;
    if u32::try_from(&get(&response, w!("ReturnValue"))?).ok() != Some(0) {
        return Err("AX210 Restart 返回非零结果".into());
    }
    let after = read_target(&s).map_err(unknown)?.reading;
    if after.id != expected.id || after.driver != expected.driver || after.value != desired {
        return Err("restart-unconfirmed: SMPS 写后读数不符".into());
    }
    Ok(after)
}
