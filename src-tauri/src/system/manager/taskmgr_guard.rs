//! Opt-in, native-only guard for verified Task Manager background duplicates.
//! No arbitrary target names, scripts, automatic elevation, or hardware access.
use super::{
    taskmgr_policy::{self, Candidate, Identity},
    win,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::OnceLock,
    time::{Duration, Instant},
};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{CloseHandle, ERROR_NO_MORE_FILES, HANDLE, LPARAM, WAIT_ABANDONED, WAIT_OBJECT_0},
        Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
        Storage::FileSystem::SYNCHRONIZE,
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            RemoteDesktop::ProcessIdToSessionId,
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
            Threading::{
                CreateMutexW, GetCurrentProcess, GetCurrentProcessId, OpenProcess,
                OpenProcessToken, TerminateProcess, WaitForSingleObject, PROCESS_ACCESS_RIGHTS,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
            },
        },
        UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible},
    },
};

const INTERVAL: Duration = Duration::from_secs(15);
const HISTORY_LIMIT: usize = 40;
const WINDOW_LIMIT: usize = 128;
const WINDOW: Duration = Duration::from_secs(600);

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

struct RunLock(Handle);
impl RunLock {
    fn acquire() -> win::Outcome<Self> {
        let name = win::wide(format!(
            r"Local\OpenRevo.TaskmgrGuard.{}",
            session(std::process::id())?
        ));
        let handle = Handle(
            unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) }.map_err(win::error)?,
        );
        let wait = unsafe { WaitForSingleObject(handle.0, 0) };
        if wait != WAIT_OBJECT_0 && wait != WAIT_ABANDONED {
            return Err("另一会话正在检查任务管理器，稍后重试。".into());
        }
        Ok(Self(handle))
    }
}
impl Drop for RunLock {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::System::Threading::ReleaseMutex(self.0 .0);
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Event {
    time_ms: u64,
    detected: usize,
    closed: Vec<u32>,
    blocked: usize,
    available_before: Option<u64>,
    available_after: Option<u64>,
    detail: String,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    enabled: bool,
    events: Vec<Event>,
}

#[derive(Clone, Default, Serialize)]
pub(crate) struct Status {
    enabled: bool,
    elevated: bool,
    checked_ms: Option<u64>,
    detected: usize,
    verified: usize,
    hidden: usize,
    unverified: usize,
    error: Option<String>,
    events: Vec<Event>,
}
struct State {
    saved: Saved,
    status: Status,
    previous: BTreeSet<Identity>,
    window: Instant,
    window_closed: usize,
}
static STATE: OnceLock<Mutex<State>> = OnceLock::new();
static CYCLE: Mutex<()> = Mutex::new(());

fn path() -> win::Outcome<PathBuf> {
    Ok(win::state_dir()?.join("taskmgr-guard-v1.json"))
}
fn read() -> win::Outcome<Saved> {
    win::as_user(|| {
        let path = path()?;
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Saved::default()),
            Err(e) => Err(win::error(e)),
            Ok(meta) => {
                win::checked_path(&path)?;
                if meta.len() > 1024 * 1024 {
                    return Err("守护设置文件过大".into());
                }
                let mut saved: Saved =
                    serde_json::from_slice(&std::fs::read(path).map_err(win::error)?)
                        .map_err(win::error)?;
                saved.events.truncate(HISTORY_LIMIT);
                Ok(saved)
            }
        }
    })
}
fn persist(saved: &Saved) -> win::Outcome<()> {
    win::as_user(|| {
        let path = path()?;
        let _parents = win::pin_parents(&path)?;
        let data = serde_json::to_vec(saved).map_err(win::error)?;
        crate::system::config::persist_file(&path, &data).map_err(win::error)
    })
}
fn state() -> &'static Mutex<State> {
    STATE.get_or_init(|| {
        let (saved, error) = match read() {
            Ok(s) => (s, None),
            Err(e) => (Saved::default(), Some(e)),
        };
        Mutex::new(State {
            status: Status {
                enabled: saved.enabled,
                error,
                events: saved.events.clone(),
                elevated: elevated(),
                ..Status::default()
            },
            saved,
            previous: BTreeSet::new(),
            window: Instant::now(),
            window_closed: 0,
        })
    })
}
fn elevated() -> bool {
    unsafe {
        let mut raw = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw).is_err() {
            return false;
        }
        let token = Handle(raw);
        let mut elevation = TOKEN_ELEVATION::default();
        let mut returned = 0;
        GetTokenInformation(
            token.0,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
        .is_ok()
            && elevation.TokenIsElevated != 0
    }
}
fn visible() -> win::Outcome<BTreeSet<u32>> {
    unsafe extern "system" fn visit(
        window: windows::Win32::Foundation::HWND,
        data: LPARAM,
    ) -> windows::Win32::Foundation::BOOL {
        if IsWindowVisible(window).as_bool() {
            let mut pid = 0;
            GetWindowThreadProcessId(window, Some(&mut pid));
            (*(data.0 as *mut BTreeSet<u32>)).insert(pid);
        }
        windows::Win32::Foundation::BOOL(1)
    }
    let mut found = BTreeSet::new();
    unsafe {
        EnumWindows(
            Some(visit),
            LPARAM((&mut found as *mut BTreeSet<u32>) as isize),
        )
    }
    .map_err(win::error)?;
    Ok(found)
}
fn session(pid: u32) -> win::Outcome<u32> {
    let mut id = 0;
    unsafe { ProcessIdToSessionId(pid, &mut id) }.map_err(win::error)?;
    Ok(id)
}
fn verify(handle: HANDLE, pid: u32, expected: &std::path::Path) -> win::Outcome<u64> {
    if pid <= 4
        || pid == std::process::id()
        || session(pid)? != session(unsafe { GetCurrentProcessId() })?
    {
        return Err("不是当前桌面会话中的目标进程".into());
    }
    win::same_desktop_process(handle)?;
    let image = win::process_image(handle).ok_or("无法核实任务管理器程序路径")?;
    if !image
        .to_string_lossy()
        .eq_ignore_ascii_case(&expected.to_string_lossy())
    {
        return Err("不是 Windows 系统目录中的任务管理器".into());
    }
    win::creation(handle)
}
struct Census {
    rows: Vec<Candidate>,
    detected: usize,
    unverified: usize,
}
fn census() -> win::Outcome<Census> {
    win::verify_account()?;
    let windows = visible()?;
    let expected = win::system_dir()?.join("Taskmgr.exe");
    let snapshot =
        Handle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.map_err(win::error)?);
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut result = Census {
        rows: Vec::new(),
        detected: 0,
        unverified: 0,
    };
    unsafe { Process32FirstW(snapshot.0, &mut entry) }.map_err(win::error)?;
    for _ in 0..16384 {
        let end = entry
            .szExeFile
            .iter()
            .position(|c| *c == 0)
            .unwrap_or(entry.szExeFile.len());
        let image_name = String::from_utf16_lossy(&entry.szExeFile[..end]);
        if image_name.eq_ignore_ascii_case("Taskmgr.exe") {
            // Other sessions never contribute to the duplicate threshold.
            if session(entry.th32ProcessID).ok() == session(std::process::id()).ok() {
                result.detected += 1;
                let verified = (|| {
                    let handle = Handle(
                        unsafe {
                            OpenProcess(
                                PROCESS_QUERY_LIMITED_INFORMATION,
                                false,
                                entry.th32ProcessID,
                            )
                        }
                        .map_err(win::error)?,
                    );
                    let created = verify(handle.0, entry.th32ProcessID, &expected)?;
                    let created_ms = created / 10_000;
                    let age_ms = super::now_ms()
                        .saturating_add(11_644_473_600_000)
                        .saturating_sub(created_ms);
                    Ok::<_, String>(Candidate {
                        identity: Identity {
                            pid: entry.th32ProcessID,
                            created,
                        },
                        visible: windows.contains(&entry.th32ProcessID),
                        age_ms,
                    })
                })();
                match verified {
                    Ok(row) => result.rows.push(row),
                    Err(_) => result.unverified += 1,
                }
            }
        }
        if let Err(error) = unsafe { Process32NextW(snapshot.0, &mut entry) } {
            if error.code() != ERROR_NO_MORE_FILES.to_hresult() {
                return Err(win::error(error));
            }
            break;
        }
    }
    Ok(result)
}
fn available() -> Option<u64> {
    let mut memory = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe { GlobalMemoryStatusEx(&mut memory) }
        .ok()
        .map(|_| memory.ullAvailPhys)
}
fn terminate(id: Identity) -> win::Outcome<()> {
    let expected = win::system_dir()?.join("Taskmgr.exe");
    // Reopen with minimal rights, then validate identity on the very handle used to terminate.
    let rights = PROCESS_QUERY_LIMITED_INFORMATION
        | PROCESS_TERMINATE
        | PROCESS_ACCESS_RIGHTS(SYNCHRONIZE.0);
    let handle = Handle(unsafe { OpenProcess(rights, false, id.pid) }.map_err(win::error)?);
    if verify(handle.0, id.pid, &expected)? != id.created {
        return Err("PID 已复用，已跳过".into());
    }
    let current = census()?;
    if current.rows.len() < 2
        || current
            .rows
            .iter()
            .any(|row| row.identity == id && row.visible)
        || current
            .rows
            .iter()
            .map(|r| r.identity)
            .max_by_key(|i| (i.created, i.pid))
            == Some(id)
    {
        return Err("窗口或保留实例已改变，已跳过".into());
    }
    if visible()?.contains(&id.pid) {
        return Err("进程已有可见窗口，已跳过".into());
    }
    unsafe { TerminateProcess(handle.0, 0) }.map_err(win::error)?;
    if unsafe { WaitForSingleObject(handle.0, 500) } != WAIT_OBJECT_0 {
        return Err("已请求结束，但尚未确认退出".into());
    }
    Ok(())
}
fn tick() -> win::Outcome<Status> {
    let _cycle = CYCLE.lock();
    let _run = RunLock::acquire()?;
    let census = census()?;
    let mut state = state().lock();
    if state.status.checked_ms.is_none() {
        crate::system::boot_trace::boot_log(
            "TASKMGR_GUARD",
            &format!(
                "First audit: enabled={}, detected={}, verified={}, unverified={}",
                state.saved.enabled,
                census.detected,
                census.rows.len(),
                census.unverified
            ),
        );
    }
    let selection = if state.saved.enabled {
        taskmgr_policy::select(&census.rows, &state.previous)
    } else {
        Vec::new()
    };
    state.previous = census.rows.iter().map(|row| row.identity).collect();
    state.status.checked_ms = Some(super::now_ms());
    state.status.detected = census.detected;
    state.status.verified = census.rows.len();
    state.status.hidden = census.rows.iter().filter(|row| !row.visible).count();
    state.status.unverified = census.unverified;
    if state.window.elapsed() >= WINDOW {
        state.window = Instant::now();
        state.window_closed = 0;
    }
    if state.saved.enabled {
        state.status.error = None;
    }
    if !selection.is_empty() {
        if state.window_closed >= WINDOW_LIMIT {
            state.status.error = Some("重复启动过于频繁，本轮暂停处理，稍后重试。".into());
            return Ok(state.status.clone());
        }
        let mut event = Event {
            time_ms: super::now_ms(),
            detected: census.detected,
            available_before: available(),
            ..Event::default()
        };
        for id in selection
            .into_iter()
            .take(WINDOW_LIMIT.saturating_sub(state.window_closed))
        {
            match terminate(id) {
                Ok(()) => {
                    event.closed.push(id.pid);
                    state.window_closed += 1;
                }
                Err(error) => {
                    event.blocked += 1;
                    if event.detail.is_empty() {
                        event.detail = error;
                    }
                }
            }
        }
        event.available_after = available();
        if event.blocked == 0 {
            event.detail = format!(
                "已确认结束 {} 个后台重复实例，保留可见窗口和至少一个实例。",
                event.closed.len()
            );
        }
        state.saved.events.insert(0, event);
        state.saved.events.truncate(HISTORY_LIMIT);
        state.status.events = state.saved.events.clone();
        if let Err(error) = persist(&state.saved) {
            state.status.error = Some(format!("处理记录未保存：{error}"));
        }
    }
    Ok(state.status.clone())
}

pub(crate) fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let _ = state();
    if let Err(error) = std::thread::Builder::new()
        .name("taskmgr-guard".into())
        .spawn(|| loop {
            let enabled = state().lock().saved.enabled;
            if enabled {
                if let Err(error) = tick() {
                    state().lock().status.error = Some(error);
                }
            }
            std::thread::sleep(INTERVAL);
        })
    {
        state().lock().status.error = Some(error.to_string());
    }
}

#[tauri::command]
pub(crate) fn get_taskmgr_guard_status(window: tauri::WebviewWindow) -> Result<Status, String> {
    super::authorize(&window, true)?;
    Ok(state().lock().status.clone())
}
#[tauri::command]
pub(crate) fn set_taskmgr_guard_enabled(
    window: tauri::WebviewWindow,
    enabled: bool,
) -> Result<Status, String> {
    super::authorize(&window, true)?;
    let _cycle = CYCLE.lock();
    let mut state = state().lock();
    let mut saved = state.saved.clone();
    saved.enabled = enabled;
    persist(&saved)?;
    state.saved = saved;
    state.previous.clear();
    state.status.enabled = enabled;
    state.status.error = None;
    Ok(state.status.clone())
}
#[tauri::command]
pub(crate) async fn check_taskmgr_guard(window: tauri::WebviewWindow) -> Result<Status, String> {
    super::authorize(&window, true)?;
    tauri::async_runtime::spawn_blocking(tick)
        .await
        .map_err(win::error)?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn taskmgr_guard_live_read_only_census() {
        // Reads process identities only; no worker, persistence, or termination is invoked.
        let result = census().unwrap();
        assert!(result.rows.len() <= result.detected);
        if let Ok(pid) = std::env::var("TASKMGR_GUARD_EXPECT_PID") {
            let pid: u32 = pid.parse().unwrap();
            let handle = Handle(
                unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.unwrap(),
            );
            assert_eq!(session(pid).unwrap(), session(std::process::id()).unwrap());
            assert!(win::process_image(handle.0)
                .unwrap()
                .ends_with("Taskmgr.exe"));
            assert!(
                result.detected > 0,
                "a live same-session Taskmgr must be enumerated"
            );
        }
        println!(
            "verified={} unverified={} detected={}",
            result.rows.len(),
            result.unverified,
            result.detected
        );
    }
    #[test]
    fn taskmgr_guard_is_disabled_for_new_installations() {
        assert!(!Saved::default().enabled);
        let mut saved: Saved = serde_json::from_str("{}").unwrap();
        assert!(!saved.enabled);
        saved.enabled = true;
        let reloaded: Saved =
            serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        assert!(reloaded.enabled);
    }
}
