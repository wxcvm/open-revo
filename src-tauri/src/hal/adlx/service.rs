//! Process-wide ADLX entry points used by the Tauri commands.
//!
//! Why a dedicated thread: the ADLX runtime is initialized and terminated per process, and the live
//! driver test proved it is thread-affine - two worker threads each doing
//! `ADLXInitialize`/`ADLXTerminate` (even when serialized by a mutex) faulted with
//! STATUS_ACCESS_VIOLATION. So one worker thread owns the ADLX session for the whole process:
//!
//! * it opens the session lazily on the first request and keeps it open (no init/terminate churn),
//! * every request runs on that thread, which serializes ADLX access,
//! * when the app invokes `shutdown` (or all senders drop) it releases every interface first, then calls
//!   `ADLXTerminate`, then unloads the DLL - all on the same thread that initialized ADLX.
//!
//! The session ledger (settings this app changed plus their pre-change values) lives on that thread
//! too, so it survives across commands without keeping any driver handle in the UI layer.

use std::io::Read;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use super::engine::*;
use super::session::AdlxSession;

enum Job {
    State(SyncSender<DriverGraphicsState>),
    Metrics,
    SetToggle(GfxFeature, bool, SyncSender<Result<UpdateReport, String>>),
    SetChillFps(i32, i32, SyncSender<Result<UpdateReport, String>>),
    SetFrtcFps(i32, SyncSender<Result<UpdateReport, String>>),
    Restore(SyncSender<Result<RestoreReport, String>>),
    ChangedFields(SyncSender<Vec<String>>),
    Shutdown(SyncSender<()>),
}

struct Request {
    job: Job,
    deadline: Instant,
}

struct AdlxWorker {
    tx: SyncSender<Request>,
}

static WORKER: OnceLock<AdlxWorker> = OnceLock::new();
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const PROBE_FLAG: &str = "--openrevo-adlx-probe";
static SESSION_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Helper-process entry for one ADLX probe. The process exits immediately after reporting,
/// so driver threads left behind by a failed initialization die with the helper instead of
/// accumulating in the UI process.
pub fn probe_helper_entry() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(PROBE_FLAG)) {
        return None;
    }
    if args.next().is_some() {
        return Some(2);
    }
    match AdlxSession::open() {
        Ok(session) => {
            println!("{}", session.version());
            drop(session);
            Some(0)
        }
        Err(reason) => {
            println!("{reason}");
            Some(2)
        }
    }
}

fn probe_supported() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|error| format!("无法定位 OpenRevo 程序：{error}"))?;
    let is_app = exe.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.eq_ignore_ascii_case("open-revo.exe"));
    if !is_app {
        // Tests and diagnostic examples keep the direct path; they do not host the Tauri app.
        return AdlxSession::open().map(|_| ());
    }
    let mut child = Command::new(&exe)
        .arg(PROBE_FLAG)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|error| format!("无法启动 ADLX 探测进程：{error}"))?;
    let deadline = Instant::now() + Duration::from_secs(12);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("ADLX 探测进程超时".into());
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("无法读取 ADLX 探测结果：{error}"));
            }
        }
    };
    let mut output = String::new();
    if let Some(stdout) = child.stdout.take() {
        let _ = stdout.take(4096).read_to_string(&mut output);
    }
    if status.success() {
        Ok(())
    } else {
        let detail = output.trim();
        Err(if detail.is_empty() {
            format!("ADLX 探测进程退出码 {:?}", status.code())
        } else {
            format!("ADLX 探测：{detail}")
        })
    }
}

fn adlx_support() -> Result<(), String> {
    static SUPPORT: OnceLock<Result<(), String>> = OnceLock::new();
    SUPPORT.get_or_init(probe_supported).clone()
}

fn worker() -> &'static AdlxWorker {
    WORKER.get_or_init(|| {
        // A bounded request queue prevents unlimited pending driver work. Replies have
        // their own channel, and expired queued jobs are never executed.
        let (tx, rx) = sync_channel::<Request>(1);
        std::thread::Builder::new()
            .name("adlx-driver".into())
            .spawn(move || adlx_thread_main(rx))
            .expect("failed to spawn the ADLX worker thread");
        AdlxWorker { tx }
    })
}

fn adlx_thread_main(rx: Receiver<Request>) {
    let mut session: Option<AdlxSession> = None;
    let mut ledger = Ledger::new();
    let mut last_error = session_error();
    let mut unavailable: Option<String> = None;

    while let Ok(request) = rx.recv() {
        if Instant::now() >= request.deadline {
            continue;
        }
        let job = request.job;
        if let Job::Shutdown(reply) = job {
            drop(session.take());
            SESSION_ACTIVE.store(false, Ordering::Release);
            let _ = reply.send(());
            break;
        }
        // Probe and initialize once per process. Failed ADLX initialization leaves AMD
        // atiadlxx.dll worker threads behind on some drivers (e.g. Radeon 880M reporting no
        // GPU); retrying every 10 seconds accumulated hundreds of them and later crashed the
        // process inside atiadlxx.dll. The probe runs in a short-lived helper process, and a
        // failed result is sticky until OpenRevo restarts.
        if session.is_none() && unavailable.is_none() {
            match adlx_support() {
                Ok(()) => match AdlxSession::open() {
                    Ok(s) => {
                        SESSION_ACTIVE.store(true, Ordering::Release);
                        session = Some(s);
                    }
                    Err(reason) => {
                        log_adlx_unavailable(&reason);
                        last_error = reason.clone();
                        unavailable = Some(reason);
                    }
                },
                Err(reason) => {
                    log_adlx_unavailable(&reason);
                    last_error = reason.clone();
                    unavailable = Some(reason);
                }
            }
        }

        match job {
            Job::Metrics => {
                if let Some(s) = session.as_ref() {
                    *metric_cache().lock() = Some((Instant::now(), s.metrics()));
                }
            }
            Job::State(reply) => {
                let state = match session.as_ref() {
                    Some(s) => read_with_ledger(s, &mut ledger),
                    None => DriverGraphicsState::unavailable(last_error.clone()),
                };
                let _ = reply.send(state);
            }
            Job::SetToggle(feature, enabled, reply) => {
                let result = with_controller(&session, &last_error, &mut ledger, |c| {
                    c.apply_toggle(feature, enabled)
                });
                let _ = reply.send(result);
            }
            Job::SetChillFps(min, max, reply) => {
                let result = with_controller(&session, &last_error, &mut ledger, |c| {
                    c.apply_chill_fps(min, max)
                });
                let _ = reply.send(result);
            }
            Job::SetFrtcFps(fps, reply) => {
                let result = with_controller(&session, &last_error, &mut ledger, |c| {
                    c.apply_frtc_fps(fps)
                });
                let _ = reply.send(result);
            }
            Job::Restore(reply) => {
                let result =
                    with_controller(&session, &last_error, &mut ledger, |c| c.restore_session());
                let _ = reply.send(result);
            }
            Job::Shutdown(_) => unreachable!(),
            Job::ChangedFields(reply) => {
                let _ = reply.send(ledger.changed_keys());
            }
        }
    }

    // Shutdown: this is the thread that called ADLXInitialize, and `AdlxSession::drop` releases all
    // interfaces, calls ADLXTerminate, then unloads the DLL.
    drop(session);
}

/// Kept for the "why is this panel empty" path; avoids pulling the logger into tests.
fn log_adlx_unavailable(reason: &str) {
    if std::env::var_os("OPENREVO_ADLX_QUIET").is_none() {
        crate::log_warn!("HAL", "ADLX graphics controls unavailable: {}", reason);
    }
}

fn session_error() -> String {
    "ADLX session is not available on this system".to_string()
}

fn read_with_ledger(session: &AdlxSession, ledger: &mut Ledger) -> DriverGraphicsState {
    let mut controller = GfxController::new(session.backend(), std::mem::take(ledger));
    let state = controller.state();
    *ledger = controller.into_ledger();
    state
}

/// Runs `op` with the process ledger swapped into a fresh controller, then stores it back.
///
/// The closure is monomorphic over the borrow of `session`, so the drop order stays explicit:
/// controller -> backend -> (session, owned by the worker).
fn with_controller<T>(
    session: &Option<AdlxSession>,
    last_error: &str,
    ledger: &mut Ledger,
    op: impl FnOnce(&mut GfxController<super::session::AdlxBackend<'_>>) -> T,
) -> Result<T, String> {
    let session = session.as_ref().ok_or_else(|| last_error.to_string())?;
    let mut controller = GfxController::new(session.backend(), std::mem::take(ledger));
    let result = op(&mut controller);
    *ledger = controller.into_ledger();
    Ok(result)
}

fn dispatch<T>(make: impl FnOnce(SyncSender<T>) -> Job) -> Result<T, String> {
    let (tx, rx) = sync_channel::<T>(0);
    worker()
        .tx
        .try_send(Request {
            job: make(tx),
            deadline: Instant::now() + Duration::from_secs(15),
        })
        .map_err(|e| format!("ADLX worker busy or disconnected: {e}"))?;
    rx.recv_timeout(Duration::from_secs(15))
        .map_err(|e| format!("ADLX response not confirmed ({e}); an executing driver call cannot be cancelled. Re-read before retrying; restart OpenRevo if the driver remains unresponsive"))
}

/// Read-only: never initializes anything if the DLL/driver is missing; the state then carries
/// `available: false` and the reason.
pub fn read_state() -> DriverGraphicsState {
    dispatch(Job::State).unwrap_or_else(|reason| DriverGraphicsState::unavailable(reason))
}

pub fn set_toggle(feature: GfxFeature, enabled: bool) -> Result<UpdateReport, String> {
    dispatch(|reply| Job::SetToggle(feature, enabled, reply))?
}

pub fn set_chill_fps(min: i32, max: i32) -> Result<UpdateReport, String> {
    dispatch(|reply| Job::SetChillFps(min, max, reply))?
}

pub fn set_frtc_fps(fps: i32) -> Result<UpdateReport, String> {
    dispatch(|reply| Job::SetFrtcFps(fps, reply))?
}

pub fn restore_session() -> Result<RestoreReport, String> {
    dispatch(Job::Restore)?
}

/// Session bookkeeping on the owning worker (used by tests and diagnostics).
/// A first request can lazily initialize the worker's driver session; no setting is written.
pub fn changed_fields() -> Vec<String> {
    dispatch(Job::ChangedFields).unwrap_or_default()
}

/// Absolute path this module would load; exposed for diagnostics/tests.
pub fn dll_path() -> Result<String, String> {
    super::session::system_adlx_dll_path()
}

/// Do not initialize ADLX merely to shut it down. Release on its owning thread.
pub fn shutdown() {
    if let Some(worker) = WORKER.get() {
        let (tx, rx) = sync_channel(0);
        if worker
            .tx
            .try_send(Request {
                job: Job::Shutdown(tx),
                deadline: Instant::now() + Duration::from_secs(2),
            })
            .is_ok()
        {
            let _ = rx.recv_timeout(Duration::from_secs(2));
        }
    }
}

fn metric_cache() -> &'static parking_lot::Mutex<Option<(Instant, super::metrics::DriverMetrics)>> {
    static CACHE: OnceLock<parking_lot::Mutex<Option<(Instant, super::metrics::DriverMetrics)>>> =
        OnceLock::new();
    CACHE.get_or_init(|| parking_lot::Mutex::new(None))
}
/// Nonblocking telemetry: enqueue a read at most once a second. Never wait on the driver
/// in the heartbeat thread, never reuse samples older than five seconds or another adapter.
pub fn cached_metrics(name: &str) -> Option<super::metrics::DriverMetrics> {
    if !name.to_ascii_lowercase().contains("radeon") {
        return None;
    }
    // Optional telemetry enrichment must never initialize ADLX by itself. Only an explicit
    // graphics-panel request may open a session; polling reuses metrics from that session.
    if !SESSION_ACTIVE.load(Ordering::Acquire) {
        return None;
    }
    static REQUEST: parking_lot::Mutex<Option<Instant>> = parking_lot::Mutex::new(None);
    let mut request = REQUEST.lock();
    if request.map_or(true, |at| at.elapsed() >= Duration::from_secs(1)) {
        *request = Some(Instant::now());
        let _ = worker().tx.try_send(Request {
            job: Job::Metrics,
            deadline: Instant::now() + Duration::from_secs(2),
        });
    }
    drop(request);
    metric_cache()
        .lock()
        .as_ref()
        .filter(|(at, m)| {
            at.elapsed() < Duration::from_secs(5) && m.gpu_name.eq_ignore_ascii_case(name)
        })
        .map(|(_, m)| m.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telemetry_never_initializes_adlx_without_an_explicit_session() {
        assert!(!SESSION_ACTIVE.load(Ordering::Acquire));
        assert!(cached_metrics("AMD Radeon(TM) 880M Graphics").is_none());
        assert!(WORKER.get().is_none());
    }
}
