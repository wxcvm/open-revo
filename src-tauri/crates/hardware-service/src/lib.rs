//! Versioned local protocol. No opaque payloads, file paths, or driver commands.
use serde::{Deserialize, Serialize};
use std::{
    fs::OpenOptions,
    io::{Read, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{
    core::w,
    Win32::{
        Storage::FileSystem::SECURITY_SQOS_PRESENT,
        System::{
            Pipes::{GetNamedPipeServerProcessId, PeekNamedPipe},
            Services::*,
        },
    },
};

pub const PIPE: &str = r"\\.\pipe\OpenRevo.Hardware.v1";
pub const MAX_REPLY: usize = 4096;
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Status {},
    Telemetry {},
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
        service_pid().ok_or("未连接硬件服务。请使用全机安装版并检查 OpenRevoHardware 服务。")?;
    exchange(PIPE, pid, &data)
}

#[doc(hidden)]
pub fn exchange(name: &str, pid: u32, data: &[u8]) -> Reply {
    let mut pipe = OpenOptions::new()
        // FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE; not FILE_CREATE_PIPE_INSTANCE.
        .read(true)
        .write(true)
        .access_mode(0x100083)
        .security_qos_flags(SECURITY_SQOS_PRESENT)
        .open(name)
        .map_err(|e| format!("硬件服务暂不可用：{e}"))?;
    let mut actual = 0;
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut actual) } == 0
        || actual != pid
    {
        return Err("硬件服务身份未确认".into());
    }
    pipe.write_all(data).map_err(|e| e.to_string())?;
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
                return Err("服务回执过长".into());
            }
            let mut buf = vec![0; available as usize];
            pipe.read_exact(&mut buf).map_err(|e| e.to_string())?;
            let _ = pipe.write_all(b"K");
            return serde_json::from_slice::<Reply>(&buf).map_err(|e| e.to_string())?;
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
