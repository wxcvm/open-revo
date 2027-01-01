//! Explicit, typed desktop maintenance. Script text is bundled; inputs are data.
use super::{desktop_apps, inventory, now_ms, serial, win};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, sync::OnceLock, time::Duration};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Lane {
    Protection,
    Updates,
    Install,
    Apps,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Request {
    DefenderScan { full: bool },
    DefenderSignatures,
    FindUpdates,
    InstallUpdates { catalog: u64, keys: Vec<String> },
    Uninstall { key: String, name: String },
}

#[derive(Clone, Serialize)]
pub(crate) struct Job {
    id: u64,
    state: &'static str,
    started_ms: u64,
    finished_ms: Option<u64>,
    result: Option<Value>,
    error: Option<String>,
    #[serde(skip)]
    desktop_check: Option<desktop_apps::Registration>,
}

fn jobs() -> &'static Mutex<BTreeMap<Lane, Job>> {
    static JOBS: OnceLock<Mutex<BTreeMap<Lane, Job>>> = OnceLock::new();
    JOBS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn request(operation: &str, args: Value, timeout: Duration) -> win::Outcome<Value> {
    inventory::provider(
        include_str!("maintenance.ps1"),
        operation,
        &[
            ("OPENREVO_MANAGER_OPERATION", operation.to_owned()),
            ("OPENREVO_MANAGER_INPUT", args.to_string()),
            (
                "OPENREVO_MANAGER_SYSTEM",
                win::system_dir()?.to_string_lossy().into_owned(),
            ),
        ],
        timeout,
    )
}

pub(super) fn protection() -> win::Outcome<Value> {
    request("protection", Value::Null, Duration::from_secs(18))
}

pub(super) fn protection_probe() -> win::Outcome<Value> {
    request("protection_probe", Value::Null, Duration::from_secs(18))
}

pub(super) fn status(lane: Lane) -> Option<Job> {
    jobs().lock().get(&lane).cloned()
}

pub(super) fn running() -> bool {
    jobs().lock().values().any(|job| job.state == "running")
}

fn removal_result(registration: &desktop_apps::Registration) -> Value {
    let (readback, warning) = match registration.readback() {
        Ok(state) => (Some(state), None),
        Err(error) => (None, Some(error)),
    };
    serde_json::json!({
        "name": registration.name,
        "removed": readback == Some(desktop_apps::Readback::Removed),
        "reboot_required": false,
        "code": null,
        "desktop_handoff": true,
        "readback": readback,
        "warning": warning,
    })
}

pub(super) fn read_uninstall(id: u64) -> win::Outcome<Job> {
    let registration = status(Lane::Apps)
        .filter(|job| job.id == id && job.state == "complete")
        .and_then(|job| job.desktop_check)
        .ok_or("没有可核对的桌面卸载任务。")?;
    let result = removal_result(&registration);
    let mut all = jobs().lock();
    let job = all.get_mut(&Lane::Apps).filter(|job| job.id == id)
        .ok_or("已切换卸载任务。")?;
    job.result = Some(result);
    Ok(job.clone())
}

pub(super) fn launch(owner: usize, action: Request) -> win::Outcome<Job> {
    let (lane, operation, args, message, timeout) = match action {
        Request::DefenderScan { full } => (
            Lane::Protection,
            "scan",
            serde_json::json!({ "full": full }),
            None,
            Duration::from_secs(if full { 4 * 3600 } else { 45 * 60 }),
        ),
        Request::DefenderSignatures => (
            Lane::Protection,
            "signatures",
            Value::Null,
            None,
            Duration::from_secs(240),
        ),
        Request::FindUpdates => (
            Lane::Updates,
            "updates",
            Value::Null,
            None,
            Duration::from_secs(240),
        ),
        Request::InstallUpdates { catalog, keys } => {
            if keys.is_empty()
                || keys.len() > 8
                || keys.iter().collect::<std::collections::BTreeSet<_>>().len() != keys.len()
            {
                return Err("请选择 1–8 项不同的 Windows 更新。".into());
            }
            let snapshot = status(Lane::Updates)
                .filter(|j| {
                    j.id == catalog
                        && j.state == "complete"
                        && now_ms().saturating_sub(j.finished_ms.unwrap_or(0)) < 30 * 60 * 1000
                })
                .ok_or("更新清单已更换或超过 30 分钟，请重新检查。")?;
            let rows = snapshot
                .result
                .as_ref()
                .and_then(|v| v.get("rows"))
                .and_then(Value::as_array)
                .ok_or("Windows 没有返回可安装更新清单。")?;
            let titles = keys
                .iter()
                .map(|key| {
                    rows.iter()
                        .find(|row| {
                            row["key"].as_str() == Some(key)
                                && row["installable"].as_bool() == Some(true)
                        })
                        .and_then(|row| row["title"].as_str())
                        .ok_or("选中的更新不在可直接安装清单中。")
                })
                .collect::<Result<Vec<_>, _>>()?;
            let message = format!(
                "下载并安装以下 Windows 更新？\n\n{}\n\n可能需要重启，OpenRevo 不会主动重启。",
                titles.join("\n")
            );
            (
                Lane::Install,
                "install",
                serde_json::json!({ "keys": keys }),
                Some(message),
                Duration::from_secs(4 * 3600),
            )
        }
        Request::Uninstall { key, name } => {
            let desktop = desktop_apps::valid_key(&key);
            if key.len() > 360
                || name.trim().is_empty()
                || name.len() > 512
                || name.chars().any(char::is_control)
                || !(desktop || key.starts_with("msi:") || key.starts_with("msix:"))
                || !key
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b":_.{}-".contains(&c))
            {
                return Err("没有有效的软件卸载标识。".into());
            }
            let message = format!("卸载 {name}？\n\n卸载程序可能同时移除应用的本地数据。关闭此应用，并保存工作后继续。");
            (
                Lane::Apps,
                if desktop { "desktop_uninstall" } else { "uninstall" },
                serde_json::json!({ "key": key, "name": name }),
                Some(message),
                Duration::from_secs(3600),
            )
        }
    };

    let next = Job {
        id: serial(),
        state: "running",
        started_ms: now_ms(),
        finished_ms: None,
        result: None,
        error: None,
        desktop_check: None,
    };
    {
        let mut all = jobs().lock();
        let conflicting = |key: Lane| all.get(&key).is_some_and(|j| j.state == "running");
        if conflicting(lane)
            || matches!(lane, Lane::Updates | Lane::Install)
                && (conflicting(Lane::Updates) || conflicting(Lane::Install))
        {
            return Err("此类 Windows 操作正在进行。".into());
        }
        all.insert(lane, next.clone());
    }
    let id = next.id;
    let spawned = std::thread::Builder::new()
        .name(format!("manager-{operation}"))
        .spawn(move || {
            let run = || -> win::Outcome<Option<(Value, Option<desktop_apps::Registration>)>> {
                win::verify_account()?;
                let desktop = if operation == "desktop_uninstall" {
                    Some(desktop_apps::select(
                        args["key"].as_str().ok_or("缺少桌面卸载标识。")?,
                        Some(args["name"].as_str().ok_or("缺少软件名称。")?),
                    )?)
                } else {
                    None
                };
                let _exclusive = if message.is_some() {
                    Some(
                        super::apply_lock()
                            .try_lock()
                            .ok_or("另一项维护操作尚在执行。")?,
                    )
                } else {
                    None
                };
                if let Some(target) = desktop {
                    if !desktop_apps::launch(owner, &target)? {
                        return Ok(None);
                    }
                    let registration = target.registration;
                    return Ok(Some((removal_result(&registration), Some(registration))));
                }
                if message.as_ref().is_some_and(|m| !win::confirm(owner, "确认 OpenRevo Windows 操作", m)) {
                    return Ok(None);
                }
                request(operation, args, timeout).map(|value| Some((value, None)))
            };
            let result = run();
            if let Some(job) = jobs().lock().get_mut(&lane).filter(|job| job.id == id) {
                job.finished_ms = Some(now_ms());
                match result {
                    Ok(Some((value, check))) => {
                        job.state = "complete";
                        job.result = Some(value);
                        job.desktop_check = check;
                    }
                    Ok(None) => job.state = "canceled",
                    Err(error) => {
                        job.state = "failed";
                        job.error = Some(error);
                    }
                }
            }
        });
    if let Err(error) = spawned {
        jobs().lock().remove(&lane);
        return Err(win::error(error));
    }
    Ok(next)
}
