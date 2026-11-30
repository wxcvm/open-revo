//! Reversible handling of explicitly selected, local application tool/owned windows.
use super::{now_ms, serial, win};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::OnceLock,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{BOOL, HWND, LPARAM},
    UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindow, GetWindowLongPtrW, GetWindowTextW,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, ShowWindowAsync, GWL_EXSTYLE,
        GW_OWNER, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    },
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Window {
    handle: usize,
    pid: u32,
    thread: u32,
    creation: u64,
    image: PathBuf,
    class: String,
    title: String,
}
impl Window {
    fn raw(&self) -> HWND {
        HWND(self.handle as _)
    }
    fn current(&self) -> bool {
        identify(self.raw()).as_ref() == Some(self)
    }
    fn is_minimized(&self) -> bool {
        unsafe { IsIconic(self.raw()).as_bool() }
    }
    fn app(&self) -> String {
        self.image
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
}

fn identify(hwnd: HWND) -> Option<Window> {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return None;
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if ex & WS_EX_NOACTIVATE.0 != 0
            || ex & WS_EX_TOOLWINDOW.0 == 0 && GetWindow(hwnd, GW_OWNER).is_err()
        {
            return None;
        }
        let mut title = [0u16; 512];
        let mut class = [0u16; 256];
        let n = GetWindowTextW(hwnd, &mut title);
        let c = GetClassNameW(hwnd, &mut class);
        if n <= 0 || c <= 0 || n as usize >= title.len() - 1 || c as usize >= class.len() - 1 {
            return None;
        }
        let mut pid = 0;
        let thread = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let (creation, image) = win::app_window_owner(pid).ok()?;
        Some(Window {
            handle: hwnd.0 as usize,
            pid,
            thread,
            creation,
            image,
            class: String::from_utf16_lossy(&class[..c as usize]),
            title: String::from_utf16_lossy(&title[..n as usize]),
        })
    }
}

fn visible() -> Vec<Window> {
    unsafe extern "system" fn collect(raw: HWND, p: LPARAM) -> BOOL {
        let output = &mut *(p.0 as *mut Vec<usize>);
        output.push(raw.0 as usize);
        BOOL((output.len() < 600) as i32)
    }
    let mut handles = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(collect),
            LPARAM((&mut handles as *mut Vec<usize>) as isize),
        );
    }
    handles
        .into_iter()
        .filter_map(|raw| identify(HWND(raw as _)))
        .filter(|w| !w.is_minimized())
        .take(60)
        .collect()
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Action {
    Pause { id: u64 },
    Restore { id: u64 },
    Arm { id: u64, minutes: u16 },
    Stop { id: u64 },
}
struct Lease {
    window: Window,
    until: Instant,
    expires_ms: u64,
    rule: Option<u64>,
}
struct Rule {
    example: Window,
    until: Instant,
    expires_ms: u64,
}
#[derive(Default)]
struct State {
    listed: BTreeMap<u64, Window>,
    rules: BTreeMap<u64, Rule>,
    paused: BTreeMap<u64, Lease>,
}
#[derive(Serialize)]
struct Row {
    id: u64,
    app: String,
    title: String,
    class: String,
    expires_ms: Option<u64>,
}
fn row(id: u64, w: &Window, expires_ms: Option<u64>) -> Row {
    Row {
        id,
        app: w.app(),
        title: w.title.clone(),
        class: w.class.clone(),
        expires_ms,
    }
}
#[derive(Serialize)]
pub(crate) struct Snapshot {
    visible: Vec<Row>,
    rules: Vec<Row>,
    paused: Vec<Row>,
    problem: Option<String>,
}
fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(Mutex::default)
}
fn restore(w: &Window) -> bool {
    // If the application changed the window or the user already brought it
    // back, this is no longer ours to restore.
    !w.current()
        || !w.is_minimized()
        || unsafe { ShowWindowAsync(w.raw(), SW_SHOWNOACTIVATE).as_bool() }
}
fn minimize(w: &Window) -> bool {
    w.current()
        && !w.is_minimized()
        && unsafe { ShowWindowAsync(w.raw(), SW_SHOWMINNOACTIVE).as_bool() }
}

fn tick(s: &mut State, now: Instant) {
    s.rules.retain(|_, r| r.until > now);
    s.paused.retain(|_, p| {
        if p.until <= now || p.rule.is_some_and(|id| !s.rules.contains_key(&id)) {
            !restore(&p.window)
        } else {
            p.window.current()
        }
    });
    if s.rules.is_empty() || s.paused.len() >= 32 {
        return;
    }
    for candidate in visible() {
        let rule = s.rules.iter().find(|(_, r)| {
            candidate
                .image
                .as_os_str()
                .eq_ignore_ascii_case(r.example.image.as_os_str())
                && candidate.class == r.example.class
                && candidate.title == r.example.title
        });
        let Some((&id, r)) = rule else { continue };
        if s.paused.len() >= 32 {
            break;
        }
        if s.paused.values().any(|p| p.window == candidate) {
            // A user restoration is left alone for this window instance.
            continue;
        }
        if minimize(&candidate) {
            s.paused.insert(
                serial(),
                Lease {
                    window: candidate,
                    until: r.until,
                    expires_ms: r.expires_ms,
                    rule: Some(id),
                },
            );
        }
    }
}
fn worker() -> win::Outcome<()> {
    static WORKER: OnceLock<Result<(), String>> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            std::thread::Builder::new()
                .name("manager-popup-rules".into())
                .spawn(|| loop {
                    std::thread::sleep(Duration::from_secs(2));
                    let enabled = {
                        let s = state().lock();
                        !s.rules.is_empty() || !s.paused.is_empty()
                    };
                    if enabled {
                        let _ = win::as_user(|| {
                            tick(&mut state().lock(), Instant::now());
                            Ok(())
                        });
                    }
                })
                .map(|_| ())
                .map_err(win::error)
        })
        .clone()
}

pub(super) fn snapshot(action: Option<Action>) -> win::Outcome<Snapshot> {
    if matches!(&action, Some(Action::Arm { .. } | Action::Pause { .. })) {
        worker()?;
    }
    let mut s = state().lock();
    let now = Instant::now();
    let mut problem = None;
    match action {
        Some(Action::Pause { id }) => {
            let w = s
                .listed
                .get(&id)
                .ok_or("窗口已变化，重新读取列表。")?
                .clone();
            if s.paused.len() >= 32 {
                return Err("已达到 32 个暂存窗口。".into());
            }
            if !minimize(&w) {
                return Err("Windows 未接受此窗口的最小化请求。".into());
            }
            s.paused.insert(
                serial(),
                Lease {
                    window: w,
                    until: now + Duration::from_secs(30 * 60),
                    expires_ms: now_ms() + 30 * 60 * 1000,
                    rule: None,
                },
            );
        }
        Some(Action::Restore { id }) => {
            let p = s.paused.get(&id).ok_or("窗口已恢复或退出。")?;
            if p.rule.is_some() {
                return Err("先关闭对应规则，再恢复窗口。".into());
            }
            if !restore(&p.window) {
                return Err("Windows 未确认恢复窗口请求。".into());
            }
            s.paused.remove(&id);
        }
        Some(Action::Arm { id, minutes }) => {
            if !(1..=120).contains(&minutes) || s.rules.len() >= 8 {
                return Err("每条规则 1–120 分钟，最多同时开启 8 条。".into());
            }
            let w = s
                .listed
                .get(&id)
                .filter(|w| w.current())
                .ok_or("窗口已变化，重新读取列表。")?
                .clone();
            if s.rules.values().any(|r| {
                r.example.image == w.image
                    && r.example.class == w.class
                    && r.example.title == w.title
            }) {
                return Err("此程序、标题与类别已存在活动规则。".into());
            }
            let ends = u64::from(minutes) * 60;
            s.rules.insert(
                serial(),
                Rule {
                    example: w,
                    until: now + Duration::from_secs(ends),
                    expires_ms: now_ms() + ends * 1000,
                },
            );
        }
        Some(Action::Stop { id }) => {
            s.rules.remove(&id).ok_or("规则已停止或到期。")?;
            s.paused.retain(|_, p| {
                if p.rule != Some(id) {
                    return true;
                }
                if restore(&p.window) {
                    false
                } else {
                    p.rule = None;
                    problem = Some("有窗口仍待恢复，已提供单独恢复入口。".into());
                    true
                }
            });
        }
        None => (),
    }
    tick(&mut s, now);
    let previous = std::mem::take(&mut s.listed);
    s.listed = visible()
        .into_iter()
        .map(|w| {
            let id = previous
                .iter()
                .find(|(_, old)| **old == w)
                .map(|(id, _)| *id)
                .unwrap_or_else(serial);
            (id, w)
        })
        .collect();
    Ok(Snapshot {
        visible: s.listed.iter().map(|(&id, w)| row(id, w, None)).collect(),
        rules: s
            .rules
            .iter()
            .map(|(&id, r)| row(id, &r.example, Some(r.expires_ms)))
            .collect(),
        paused: s
            .paused
            .iter()
            .filter(|(_, p)| p.window.is_minimized())
            .map(|(&id, p)| row(id, &p.window, Some(p.expires_ms)))
            .collect(),
        problem,
    })
}

pub(super) fn release() {
    let _ = win::as_user(|| {
        let mut s = state().lock();
        s.rules.clear();
        s.paused.retain(|_, p| !restore(&p.window));
        Ok(())
    });
}
