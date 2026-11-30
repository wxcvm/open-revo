//! Session-only, expressly enabled maintenance for aged .tmp/.temp files.
use super::{
    apply_lock, maintenance, now_ms, save_receipt, serial, storage, win, ItemResult, Receipt,
    VolumeDelta,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    sync::OnceLock,
    time::{Duration, Instant},
};

const THRESHOLD: u64 = 1 << 30;
const INTERVAL: Duration = Duration::from_secs(15 * 60);

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Action {
    Start { minutes: u16 },
    Stop,
}

#[derive(Clone, Serialize)]
struct Report {
    at_ms: u64,
    state: &'static str,
    observed: u64,
    moved: usize,
    skipped: usize,
    limited: bool,
    detail: Option<String>,
}
struct Lease {
    id: u64,
    until: Instant,
    expires_ms: u64,
    next: Instant,
    next_ms: u64,
}
#[derive(Default)]
struct State {
    lease: Option<Lease>,
    report: Option<Report>,
}
#[derive(Serialize)]
pub(crate) struct Status {
    active: bool,
    expires_ms: Option<u64>,
    next_ms: Option<u64>,
    last: Option<Report>,
}
fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(Mutex::default)
}
fn active(id: u64) -> bool {
    state()
        .lock()
        .lease
        .as_ref()
        .is_some_and(|l| l.id == id && l.until > Instant::now())
}
pub(super) fn stop() {
    state().lock().lease = None;
}

fn run(id: u64) -> win::Outcome<Report> {
    let mut report = Report {
        at_ms: now_ms(),
        state: "under_threshold",
        observed: 0,
        moved: 0,
        skipped: 0,
        limited: false,
        detail: None,
    };
    let protected = || {
        super::super::background_awake::active()
            || maintenance::running()
            || storage::active_scan()
            || !active(id)
    };
    if protected() {
        report.state = "deferred";
        return Ok(report);
    }
    let Some(_lock) = apply_lock().try_lock() else {
        report.state = "deferred";
        return Ok(report);
    };
    win::as_user(|| {
        let (items, limited) = storage::auto_temp_batch()?;
        report.limited = limited;
        report.observed = items
            .iter()
            .fold(0u64, |sum, i| sum.saturating_add(i.allocated.unwrap_or(0)));
        if report.observed < THRESHOLD {
            return Ok(report);
        }
        let volume = items.first().and_then(|i| win::volume(&i.path).ok());
        let mut out = Receipt {
            id: serial(),
            time_ms: report.at_ms,
            kind: "smart_cleanup".into(),
            canceled: false,
            volumes: Vec::new(),
            rows: Vec::new(),
            warning: None,
        };
        report.state = "finished";
        for item in items {
            if protected() {
                report.state = "interrupted";
                break;
            }
            let path = item.path.to_string_lossy().into_owned();
            let move_result = storage::validate_candidate(&item)
                .and_then(|()| win::recycle(&item.rule.root, &item.path, &item.stamp));
            match move_result {
                Ok(()) => {
                    report.moved += 1;
                    out.rows.push(ItemResult::new(
                        path,
                        "done",
                        "达阈值后移入 Windows 回收站。",
                    ));
                }
                Err(error) => {
                    report.skipped += 1;
                    out.rows.push(ItemResult::new(path, "unverified", error));
                }
            }
        }
        if let Some(v) = volume {
            let free_after = win::volume(Path::new(&v.root)).ok().and_then(|v| v.free);
            out.volumes.push(VolumeDelta {
                root: v.root,
                free_before: v.free,
                free_after,
            });
        }
        if !out.rows.is_empty() {
            if let Err(error) = save_receipt(&out) {
                report.detail = Some(format!("本机回执未保存：{error}"));
            }
        }
        Ok(report)
    })
}
fn worker() -> win::Outcome<()> {
    static WORKER: OnceLock<Result<(), String>> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            std::thread::Builder::new()
                .name("manager-smart-cleanup".into())
                .spawn(|| loop {
                    std::thread::sleep(Duration::from_secs(5));
                    let id = {
                        let now = Instant::now();
                        let mut s = state().lock();
                        if s.lease.as_ref().is_some_and(|l| l.until <= now) {
                            s.lease = None;
                        }
                        s.lease.as_mut().filter(|l| l.next <= now).map(|l| {
                            l.next = now + INTERVAL;
                            l.next_ms = now_ms() + INTERVAL.as_millis() as u64;
                            l.id
                        })
                    };
                    if let Some(id) = id {
                        let result = run(id).unwrap_or_else(|error| Report {
                            at_ms: now_ms(),
                            state: "failed",
                            observed: 0,
                            moved: 0,
                            skipped: 0,
                            limited: false,
                            detail: Some(error),
                        });
                        state().lock().report = Some(result);
                    }
                })
                .map(|_| ())
                .map_err(win::error)
        })
        .clone()
}

pub(super) fn control(owner: usize, action: Option<Action>) -> win::Outcome<Status> {
    match action {
        Some(Action::Start { minutes }) => {
            let seconds = u64::from(minutes) * 60;
            if !(30..=480).contains(&minutes) {
                return Err("智能整理时长须在 30 分钟至 8 小时之间。".into());
            }
            win::verify_account()?;
            worker()?;
            if win::confirm(owner, "开启限时智能整理",
                "每 15 分钟检查当前用户的旧 .tmp/.temp 文件。已知占盘达到 1 GiB 时将这些候选移入回收站。保活、扫描或其他维护期间跳过；不会自动清内存或清空回收站。") {
                let now = Instant::now();
                state().lock().lease = Some(Lease { id: serial(), until: now + Duration::from_secs(seconds),
                    expires_ms: now_ms() + seconds * 1000, next: now + Duration::from_secs(20), next_ms: now_ms() + 20_000 });
            }
        }
        Some(Action::Stop) => stop(),
        None => (),
    }
    let s = state().lock();
    let lease = s.lease.as_ref().filter(|l| l.until > Instant::now());
    Ok(Status {
        active: lease.is_some(),
        expires_ms: lease.map(|l| l.expires_ms),
        next_ms: lease.filter(|l| l.next < l.until).map(|l| l.next_ms),
        last: s.report.clone(),
    })
}
