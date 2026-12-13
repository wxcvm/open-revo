//! A single desktop panel for interactive users. Recovery is deliberately read-only.
use std::sync::atomic::{AtomicBool, Ordering};
static STANDARD: AtomicBool = AtomicBool::new(false);
pub(crate) fn standard_panel() -> bool {
    STANDARD.load(Ordering::Acquire)
}

use std::os::windows::io::{FromRawHandle, OwnedHandle};
use tauri::{AppHandle, Manager, RunEvent};
use windows::Win32::{
    Foundation::HANDLE,
    Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mode {
    Management,
    Hardware,
    RefuseBackgroundElevation,
    RefuseUnverifiedToken,
}

fn decide(elevated: Option<bool>, background: bool) -> Mode {
    match (elevated, background) {
        (Some(false), _) => Mode::Management,
        (Some(true), false) => Mode::Hardware,
        (Some(true), true) => Mode::RefuseBackgroundElevation,
        (None, _) => Mode::RefuseUnverifiedToken,
    }
}

fn is_background_arg(arg: &std::ffi::OsStr) -> bool {
    arg.eq_ignore_ascii_case("--minimized")
}

fn elevated() -> windows::core::Result<bool> {
    let mut token = HANDLE::default();
    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned = 0;
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let _token = OwnedHandle::from_raw_handle(token.0);
        GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )?;
    }
    Ok(elevation.TokenIsElevated != 0)
}

pub(crate) fn entry() -> (Mode, bool) {
    let background = std::env::args_os()
        .skip(1)
        .any(|arg| is_background_arg(&arg));
    (decide(elevated().ok(), background), background)
}

#[derive(Clone, serde::Serialize)]
pub(crate) struct Session {
    pub hardware: bool,
    pub recovery: Option<String>,
}

fn landing(args: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>) -> super::manager::Landing {
    if args
        .into_iter()
        .any(|arg| arg.as_ref().eq_ignore_ascii_case("--management"))
    {
        super::manager::Landing::Management
    } else {
        super::manager::Landing::Hardware
    }
}

pub(crate) fn request_manager(app: &AppHandle) {
    if app.state::<Session>().recovery.is_none() {
        super::window::request_main_window(app, super::window::MainWindowMode::Preferred);
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = super::manager::show_recovery(&app).await {
            crate::log_warn!("MANAGER", "Recovery window failed: {error}");
        }
    });
}

pub(crate) fn request_management(app: &AppHandle) {
    if app.state::<Session>().recovery.is_some() {
        return request_manager(app);
    }
    super::manager::request_inline(app);
}

pub(crate) fn run(background: bool) {
    use super::manager;
    let context = tauri::generate_context!();
    let page = landing(std::env::args_os().skip(1));
    let reuse_hardware = manager::activation::wants_hardware(std::env::args_os().skip(1));
    match manager::activation::startup(
        &context.config().identifier,
        background,
        reuse_hardware,
        page,
    ) {
        manager::activation::Startup::Handled => return,
        manager::activation::Startup::Recovery(reason) => return recovery(context, reason),
        manager::activation::Startup::Standard => {}
    }
    drop(context);
    STANDARD.store(true, Ordering::Release);
    crate::run_hardware();
}

// Do not contend for the stuck process's singleton or touch its battery
// recovery journal, scan history, startup items, or other shared state.
fn recovery(mut context: tauri::Context<tauri::Wry>, reason: String) {
    use super::manager;
    context.config_mut().identifier.push_str(".recovery");
    if manager::activation::show_recovery_if_running(&context.config().identifier) {
        return;
    }
    let result = tauri::Builder::default()
        .manage(Session {
            hardware: false,
            recovery: Some(reason),
        })
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            request_manager(app)
        }))
        .invoke_handler(tauri::generate_handler![
            manager::manager_session,
            manager::manager_health,
        ])
        .setup(|app| {
            if let Err(error) = manager::activation::listen(app.handle(), false) {
                crate::log_warn!("MANAGER", "Recovery window activation unavailable: {error}");
            }
            Ok(())
        })
        .build(context);
    match result {
        Ok(app) => app.run(|app, event| match event {
            RunEvent::Ready => request_manager(app),
            RunEvent::Exit => manager::activation::stop(app),
            _ => {}
        }),
        Err(error) => {
            crate::log_error!("MANAGER", "Recovery window initialization failed: {error}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_an_explicit_elevated_foreground_launch_can_open_hardware_mode() {
        assert_eq!(decide(Some(false), false), Mode::Management);
        assert_eq!(decide(Some(false), true), Mode::Management);
        assert_eq!(decide(None, false), Mode::RefuseUnverifiedToken);
        assert_eq!(decide(None, true), Mode::RefuseUnverifiedToken);
        assert_eq!(decide(Some(true), true), Mode::RefuseBackgroundElevation);
        assert_eq!(decide(Some(true), false), Mode::Hardware);
    }
}
