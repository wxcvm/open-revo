//! Standard-user Windows management runtime. Hardware requests go through the
//! fixed service protocol, not the raw hardware, extension, or updater handlers.
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, RunEvent,
};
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
    if args.into_iter().any(|arg| arg.as_ref().eq_ignore_ascii_case("--management")) {
        super::manager::Landing::Management
    } else {
        super::manager::Landing::Hardware
    }
}

pub(crate) fn request_manager(app: &AppHandle) {
    request_page(app, super::manager::Landing::Hardware);
}

pub(crate) fn request_management(app: &AppHandle) {
    request_page(app, super::manager::Landing::Management);
}

fn request_page(app: &AppHandle, landing: super::manager::Landing) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = super::manager::show_at(&app, landing).await {
            crate::log_warn!("MANAGER", "Could not open management center: {error}");
            let diagnostic = format!("OpenRevo 未能打开管理窗口。\r\n{error}");
            let app = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                use windows::{
                    core::{w, PCWSTR},
                    Win32::{
                        Foundation::HWND,
                        UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK},
                    },
                };
                let text: Vec<_> = diagnostic.encode_utf16().chain([0]).collect();
                unsafe {
                    MessageBoxW(HWND::default(), PCWSTR(text.as_ptr()), w!("OpenRevo"), MB_OK | MB_ICONERROR);
                }
                if app.state::<Session>().recovery.is_some() {
                    app.exit(1);
                }
            });
        }
    });
}

fn setup_tray(app: &AppHandle) -> tauri::Result<super::tray::TrayKeeper> {
    let hardware = MenuItem::with_id(app, "manager-hardware", "打开硬件面板", true, None::<&str>)?;
    let open = MenuItem::with_id(app, "manager-open", "打开管理中心", true, None::<&str>)?;
    let exit = MenuItem::with_id(app, "manager-exit", "退出 OpenRevo", true, None::<&str>)?;
    let (awake, timed) = super::tray::build_background_awake_items(app)?;
    let screen = super::tray::build_screen_off_item(app)?;
    let menu = Menu::with_items(app, &[&hardware, &open, &awake, &timed, &screen, &exit])?;
    let mut builder = TrayIconBuilder::with_id("openrevo-management")
        .tooltip("OpenRevo · 标准权限管理中心")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let id = event.id().as_ref();
            if !super::tray::handle_background_awake_event(app, id) {
                match id {
                    "manager-hardware" => request_manager(app),
                    "manager-open" => request_management(app),
                    "manager-exit" => app.exit(0),
                    _ => {}
                }
            }
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                request_manager(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    Ok(super::tray::TrayKeeper(builder.build(app)?))
}

pub(crate) fn run(background: bool) {
    use super::{background_awake, manager, resources, tray::TrayKeeper};
    use crate::commands::sysinfo_cmd;

    crate::system::logger::install_panic_hook();
    let context = tauri::generate_context!();
    let page = landing(std::env::args_os().skip(1));
    let reuse_hardware = manager::activation::wants_hardware(std::env::args_os().skip(1));
    match manager::activation::startup(&context.config().identifier, background, reuse_hardware, page) {
        manager::activation::Startup::Handled => return,
        manager::activation::Startup::Recovery(reason) => return recovery(context, reason),
        manager::activation::Startup::Standard => {}
    }
    let builder = tauri::Builder::default()
        .manage(Session { hardware: false, recovery: None })
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if !args
                .iter()
                .skip(1)
                .any(|arg| is_background_arg(arg.as_ref()))
            {
                request_page(app, landing(args.iter().skip(1)));
            }
        }))
        .invoke_handler(tauri::generate_handler![
            manager::manager_session,
            manager::hardware_overview::manager_hardware_overview,
            manager::manager_hardware_service,
            manager::manager_hardware_panel,
            manager::manager_quick_controls,
            manager::manager_set_quick_control,
            manager::manager_health,
            manager::taskmgr_guard::get_taskmgr_guard_status,
            manager::taskmgr_guard::set_taskmgr_guard_enabled,
            manager::taskmgr_guard::check_taskmgr_guard,
            manager::manager_protection,
            manager::manager_maintenance_status,
            manager::manager_maintenance_start,
            manager::manager_uninstall_readback,
            manager::manager_tools,
            manager::manager_popups,
            manager::manager_associations,
            manager::manager_smart_cleanup,
            manager::manager_inventory,
            manager::manager_connection,
            manager::manager_startup,
            manager::manager_shell,
            manager::manager_scan,
            manager::manager_scan_status,
            manager::manager_scan_page,
            manager::manager_scan_cancel,
            manager::manager_reveal,
            manager::manager_preview,
            manager::manager_apply,
            manager::manager_receipts,
            manager::manager_peaks,
            manager::manager_save_volume_snapshot,
            sysinfo_cmd::get_resource_snapshot,
            sysinfo_cmd::release_resource_view,
            sysinfo_cmd::get_resource_history,
            sysinfo_cmd::set_resource_history,
            sysinfo_cmd::clear_resource_history,
            sysinfo_cmd::export_resource_history_csv,
            background_awake::get_background_awake_status,
            background_awake::set_background_awake,
            super::screen_off::get_screen_off_mode,
            super::screen_off::turn_off_screen,
        ])
        .setup(|app| {
            if let Err(error) = manager::activation::listen(app.handle(), false) {
                crate::log_warn!("MANAGER", "Window activation unavailable: {error}");
            }
            background_awake::bind(app.handle());
            if let Ok(dir) = app.path().app_local_data_dir() {
                resources::start(dir.join("resource-history-v1"));
            }
            super::power_listener::start_power_event_watcher();
            // A missing system tray must not turn an explicit launch into a hidden no-op.
            match setup_tray(app.handle()) {
                Ok(tray) => {
                    app.manage(tray);
                }
                Err(error) => {
                    crate::log_warn!("MANAGER", "Management tray unavailable: {error}");
                }
            }
            Ok(())
        });

    let app = match builder.build(context) {
        Ok(app) => app,
        Err(error) => {
            crate::log_error!(
                "MANAGER",
                "Management runtime initialization failed: {error}"
            );
            return;
        }
    };
    app.run(move |app, event| match event {
        RunEvent::Ready if !background || app.try_state::<TrayKeeper>().is_none() => {
            request_page(app, page);
        }
        RunEvent::ExitRequested {
            code: None, api, ..
        } if app.try_state::<TrayKeeper>().is_some() => {
            api.prevent_exit();
        }
        RunEvent::Exit => {
            manager::activation::stop(app);
            background_awake::release();
            manager::release_session_features();
            resources::flush_on_exit();
        }
        _ => {}
    });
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
        .manage(Session { hardware: false, recovery: Some(reason) })
        .plugin(tauri_plugin_single_instance::init(|app, _, _| request_manager(app)))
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
        Err(error) => crate::log_error!("MANAGER", "Recovery window initialization failed: {error}"),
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
