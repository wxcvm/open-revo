//! Versioned local protocol. No opaque payloads, file paths, or driver commands.
use serde::{Deserialize, Serialize};
use std::{
    fs::OpenOptions,
    io::{self, Read, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::{GetLastError, ERROR_SEM_TIMEOUT},
        Storage::FileSystem::SECURITY_SQOS_PRESENT,
        System::{
            Pipes::{GetNamedPipeServerProcessId, PeekNamedPipe, WaitNamedPipeW},
            Services::*,
        },
    },
};

pub const PIPE: &str = r"\\.\pipe\OpenRevo.Hardware.v1";
pub const MAX_REPLY: usize = 4096;
mod pipe_acquire;

// Six fixed names reserve a connection for each independent kind of work.
// Each has exactly the existing protected ACL and one server instance. The
// original name remains for old clients; all new clients select a typed lane.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lane { LegacyControl, FullStatus, Telemetry, BatteryStatus, MimoStatus, MimoControl }
impl Lane {
    pub const ALL: [Self; 6] = [
        Self::LegacyControl, Self::FullStatus, Self::Telemetry, Self::BatteryStatus,
        Self::MimoStatus, Self::MimoControl,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::LegacyControl => PIPE,
            Self::FullStatus => r"\\.\pipe\OpenRevo.Hardware.v1.Status",
            Self::Telemetry => r"\\.\pipe\OpenRevo.Hardware.v1.Telemetry",
            Self::BatteryStatus => r"\\.\pipe\OpenRevo.Hardware.v1.BatteryStatus",
            Self::MimoStatus => r"\\.\pipe\OpenRevo.Hardware.v1.MimoStatus",
            Self::MimoControl => r"\\.\pipe\OpenRevo.Hardware.v1.MimoControl",
        }
    }
    pub fn for_action(action: Action) -> Self {
        match action {
            Action::Status {} => Self::FullStatus,
            Action::Telemetry {} => Self::Telemetry,
            Action::ChargeStatus {} => Self::BatteryStatus,
            Action::MimoStatus {} => Self::MimoStatus,
            Action::MimoOptIn { .. } | Action::MimoRetryRestore {} => Self::MimoControl,
            _ => Self::LegacyControl,
        }
    }
    pub fn accepts(self, action: Action) -> bool {
        self == Self::LegacyControl || self == Self::for_action(action)
    }
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Status {},
    Telemetry {},
    ChargeStatus {},
    MimoStatus {},
    MimoOptIn { expected: bool, enabled: bool },
    MimoRetryRestore {},
    Mode {
        expected: u8,
        value: u8,
    },
    Timer {
        expected: u16,
        seconds: u16,
    },
    Charge {
        enabled: u8,
        first: u8,
        second: u8,
        limit: u8,
    },
}
impl Action {
    pub fn validate(self) -> Result<Self, String> {
        match self {
            Self::Status {}
            | Self::Telemetry {}
            | Self::ChargeStatus {}
            | Self::MimoStatus {}
            | Self::MimoOptIn { .. }
            | Self::MimoRetryRestore {}
            | Self::Mode {
                expected: 2 | 3,
                value: 2 | 3,
            }
            | Self::Timer {
                seconds:
                    0 | 10 | 15 | 20 | 30 | 45 | 60 | 120 | 300 | 600 | 1200 | 1800 | 3600 | 7200
                    | 10800,
                ..
            }
            | Self::Charge {
                enabled: 0 | 1,
                first: 0..=100,
                second: 0..=100,
                limit: 1..=100,
            } => Ok(self),
            _ => Err("硬件操作或参数不受支持".into()),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Snapshot {
    pub mode: Option<u8>,
    pub timer: Option<u16>,
    pub fans: Option<(u16, u16)>,
    pub charge: Option<(u8, u8, u8)>,
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mimo: Option<MimoPolicyStatus>,
}
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct MimoPolicyStatus {
    pub enabled: bool,
    pub supported: bool,
    pub power: String,
    pub registry_value: Option<String>,
    pub original_value: Option<String>,
    pub restore_pending: bool,
    pub message: String,
}
pub type Reply = Result<Snapshot, String>;

fn service_pid() -> Option<u32> {
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return None;
        }
        let svc = OpenServiceW(scm, w!("OpenRevoHardware"), SERVICE_QUERY_STATUS);
        CloseServiceHandle(scm);
        if svc.is_null() {
            return None;
        }
        let mut status: SERVICE_STATUS_PROCESS = std::mem::zeroed();
        let mut needed = 0;
        let ok = QueryServiceStatusEx(
            svc,
            SC_STATUS_PROCESS_INFO,
            (&mut status as *mut SERVICE_STATUS_PROCESS).cast(),
            std::mem::size_of_val(&status) as u32,
            &mut needed,
        );
        CloseServiceHandle(svc);
        (ok != 0 && status.dwCurrentState == SERVICE_RUNNING && status.dwProcessId != 0)
            .then_some(status.dwProcessId)
    }
}

pub fn request(action: Action) -> Reply {
    let data = serde_json::to_vec(&action.validate()?).map_err(|e| e.to_string())?;
    let pid =
        service_pid().ok_or("未连接硬件服务（请求未发送）。请使用全机安装版并检查 OpenRevoHardware 服务。")?;
    exchange(Lane::for_action(action).name(), pid, &data)
}

#[doc(hidden)]
pub fn exchange(name: &str, pid: u32, data: &[u8]) -> Reply {
    if data.len() > 512 { return Err("请求过长（未发送）".into()); }
    let wide: Vec<_> = name.encode_utf16().chain(Some(0)).collect();
    let mut pipe = pipe_acquire::acquire(pipe_acquire::OPEN_BUDGET, || {
        OpenOptions::new()
            // FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE; not FILE_CREATE_PIPE_INSTANCE.
            .read(true)
            .write(true)
            .access_mode(0x100083)
            .security_qos_flags(SECURITY_SQOS_PRESENT)
            .open(name)
    }, |wait| {
        // The deadline covers only obtaining an unused connection. This does
        // not send an action and is not retried for identity/permission errors.
        let millis = wait.as_millis().max(1) as u32;
        if unsafe { WaitNamedPipeW(wide.as_ptr(), millis) } != 0 {
            return Ok(());
        }
        let code = unsafe { GetLastError() };
        if code == ERROR_SEM_TIMEOUT { Ok(()) } else { Err(io::Error::from_raw_os_error(code as i32)) }
    }).map_err(|e| format!("硬件服务连接失败（请求未发送）：{e}"))?;
    let mut actual = 0;
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut actual) } == 0
        || actual != pid
    {
        return Err("硬件服务身份未确认（请求未发送）".into());
    }
    // One message, one attempt. A failed/partial write may already have
    // reached the service. Never reopen or replay after this boundary.
    let sent = pipe.write(data).map_err(|e| format!("服务发送失败，结果未知，请刷新核对：{e}"))?;
    if sent != data.len() { return Err("服务发送不完整，结果未知，请刷新核对".into()); }
    let timeout = Instant::now() + Duration::from_secs(24);
    loop {
        let mut available = 0;
        if unsafe {
            PeekNamedPipe(
                pipe.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        } == 0
        {
            return Err("服务断开，结果未知，请刷新核对".into());
        }
        if available > 0 {
            if available as usize > MAX_REPLY {
                return Err("服务回执过长，结果未知，请刷新核对".into());
            }
            let mut buf = vec![0; available as usize];
            pipe.read_exact(&mut buf).map_err(|e| format!("服务回执读取失败，结果未知，请刷新核对：{e}"))?;
            let _ = pipe.write(b"K"); // acknowledgement only; not an action
            return serde_json::from_slice::<Reply>(&buf).map_err(|e| format!("服务回执解析失败，结果未知，请刷新核对：{e}"))?;
        }
        if Instant::now() >= timeout {
            return Err("硬件服务超时，结果未知，请刷新核对".into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dedicated_lanes_are_fixed_unique_and_typed() {
        use std::collections::BTreeSet;
        let names: BTreeSet<_> = Lane::ALL.iter().map(|lane| lane.name()).collect();
        assert_eq!(names.len(), Lane::ALL.len());
        assert!(names.iter().all(|name| name.starts_with(PIPE)));
        for action in [
            Action::Status {}, Action::Telemetry {}, Action::ChargeStatus {},
            Action::MimoStatus {}, Action::MimoOptIn { expected: false, enabled: true },
            Action::MimoRetryRestore {}, Action::Mode { expected: 2, value: 3 },
            Action::Charge { enabled: 1, first: 80, second: 100, limit: 60 },
        ] {
            let expected = Lane::for_action(action);
            for lane in Lane::ALL {
                assert_eq!(lane.accepts(action), lane == expected || lane == Lane::LegacyControl);
            }
        }
    }

    #[test]
    fn strict_protocol() {
        for raw in [
            r#"{"op":"status","extra":0}"#,
            r#"{"op":"execute"}"#,
            r#"{"op":"mimo_opt_in","expected":false,"enabled":true,"adapter":"Wi-Fi"}"#,
            r#"{"op":"mimo_opt_in","expected":false,"enabled":3}"#,
            r#"{"op":"mimo_status","value":"3"}"#,
            r#"{"op":"mode","value":3}"#,
            r#"{"op":"mode","expected":3,"value":255}"#,
            r#"{"op":"charge","enabled":0,"first":0,"second":0,"limit":101}"#,
            r#"{"op":"timer","expected":10,"seconds":65535}"#,
        ] {
            assert!(
                serde_json::from_str::<Action>(raw)
                    .ok()
                    .and_then(|a| a.validate().ok())
                    .is_none(),
                "{raw}"
            );
        }
        for a in [
            Action::Status {},
            Action::MimoStatus {},
            Action::ChargeStatus {},
            Action::MimoOptIn { expected: false, enabled: true },
            Action::MimoRetryRestore {},
            Action::Mode {
                expected: 2,
                value: 3,
            },
            Action::Timer {
                expected: 600,
                seconds: 0,
            },
            Action::Charge {
                enabled: 1,
                first: 80,
                second: 100,
                limit: 100,
            },
        ] {
            assert_eq!(
                serde_json::from_slice::<Action>(&serde_json::to_vec(&a).unwrap())
                    .unwrap()
                    .validate()
                    .unwrap(),
                a
            );
        }
    }
}
