use parking_lot::Mutex;
use std::sync::Arc;
use tauri::Manager;

pub mod commands;
pub mod driver;
pub mod hal;
pub mod system;
pub mod updater;

pub use openrevo_core;

use crate::driver::ec_bridge::{EcBridge, SharedEcBridge};
use crate::driver::gpu_bridge::SharedGpuBridge;

// Re-export common tray, window, and logger utilities for 100% backward compatibility
pub use crate::system::logger::{is_cli_log_active, set_cli_log_active, CLI_LOG_MODE};
pub use crate::system::tray::{
    update_tray_autostart_state, update_tray_fan_boost, update_tray_log_state,
    update_tray_power_mode, TrayKeeper, TrayMenuControls,
};
pub use crate::system::window::{ensure_window_alive, restore_and_sync_window};

struct TauriEventSink {
    app: tauri::AppHandle,
}

impl TauriEventSink {
    fn new(app: tauri::AppHandle) -> Self {
        Self { app }
    }
}

impl openrevo_core::CoreEventSink for TauriEventSink {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        use tauri::Emitter;
        let _ = self.app.emit(event, payload);
    }

    fn on_osd_notify(&self, feature: &str, value: &str) {
        crate::system::osd_window::wake_osd_if_enabled(&self.app);
        use tauri::Emitter;
        let payload = serde_json::json!({
            "feature": feature,
            "value": value
        });
        let _ = self.app.emit("osd-notify", payload);
    }

    fn on_power_mode_changed(&self, mode: u8) {
        crate::update_tray_power_mode(mode);
        crate::system::osd_window::wake_osd_if_enabled(&self.app);
        use tauri::Emitter;
        let _ = self.app.emit("physical-mode-switched", mode);
        let _ = self.app.emit_to("main", "physical-mode-switched", mode);
        let _ = self.app.emit_to("osd", "physical-mode-switched", mode);
    }

    fn on_fan_boost_changed(&self, enabled: bool) {
        crate::update_tray_fan_boost(enabled);
        crate::system::osd_window::wake_osd_if_enabled(&self.app);
        use tauri::Emitter;
        let _ = self.app.emit("fan-boost-changed", enabled);
        let _ = self.app.emit_to("main", "fan-boost-changed", enabled);
        let _ = self.app.emit_to("osd", "fan-boost-changed", enabled);
        let _ = self.app.emit("physical-fan-boost-switched", enabled);
        let _ = self.app.emit_to("main", "physical-fan-boost-switched", enabled);
        let _ = self.app.emit_to("osd", "physical-fan-boost-switched", enabled);
    }
}

pub fn run() {
    if let Some(code) = crate::hal::adlx::service::probe_helper_entry() {
        std::process::exit(code);
    }
    if let Some(code) = system::manager::protection_switch::helper_entry() {
        std::process::exit(code);
    }
    if let Some(code) = system::manager::desktop_uninstaller_helper() {
        std::process::exit(code);
    }
    use crate::system::desktop_session::{self, Mode};
    let (mode, background) = desktop_session::entry();
    match mode {
        Mode::Management => desktop_session::run(background),
        Mode::Hardware => {
            use crate::system::manager;
            let launch = manager::verify_interactive_account();
            if let Err(error) = launch {
                crate::log_warn!("HARDWARE", "Hardware session not started: {error}");
                return;
            }
            run_hardware();
        }
        // An old logon task may still exist. Never run hardware initialization
        // for an elevated background token, an unverified token, or another account.
        _ => (),
    }
}

fn run_hardware() {
    let standard = system::desktop_session::standard_panel();
    let recover_to_foreground = crate::system::window::consume_window_recovery();
    // 0. Disable WebView2 background throttling & renderer suspension for HUD overlay and widgets
    #[cfg(windows)]
    {
        let existing = std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").unwrap_or_default();
        let disable_throttling_flags = "--disable-background-timer-throttling --disable-backgrounding-occluded-windows --disable-renderer-backgrounding";
        if existing.is_empty() {
            std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", disable_throttling_flags);
        } else if !existing.contains("--disable-background-timer-throttling") {
            std::env::set_var(
                "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
                format!("{} {}", existing, disable_throttling_flags),
            );
        }
    }

    // 1. Install unconditional emergency panic hook immediately on process startup
    crate::system::logger::install_panic_hook();
    crate::system::boot_trace::init_boot_trace();
    crate::system::boot_trace::boot_log("BOOT_START", "OpenRevo engine starting up...");
    crate::system::logger::init_from_cli();

    let single_instance_plugin = crate::system::boot_trace::boot_scope("Step 5: SingleInstance Plugin", || {
        tauri_plugin_single_instance::init(|app, argv, _cwd| {
            crate::system::boot_trace::boot_log("SINGLE_INST", &format!("Another instance attempted launch with args: {:?}", argv));
            if crate::system::window::should_show_on_launch(argv.iter().skip(1), false) {
                crate::system::window::request_main_window(app, crate::system::window::MainWindowMode::Preferred);
            }
        })
    });

    tauri::Builder::default()
        .manage(crate::system::desktop_session::Session { hardware: !standard, recovery: None })
        .plugin(single_instance_plugin)
        .invoke_handler(tauri::generate_handler![
            commands::hardware_cmd::get_model_capabilities,
            commands::hardware_cmd::get_hardware_status,
            commands::sysinfo_cmd::get_system_stats,
            crate::system::manager::take_manager_request,
            crate::system::manager::manager_session,
            crate::system::manager::hardware_overview::manager_hardware_overview,
            crate::system::manager::manager_hardware_service,
            crate::system::manager::manager_quick_controls,
            crate::system::manager::manager_set_quick_control,
            crate::system::manager::manager_health,
            crate::system::manager::taskmgr_guard::get_taskmgr_guard_status,
            crate::system::manager::taskmgr_guard::set_taskmgr_guard_enabled,
            crate::system::manager::taskmgr_guard::check_taskmgr_guard,
            crate::system::manager::manager_protection,
            crate::system::manager::manager_protection_switch_state,
            crate::system::manager::manager_protection_switch_apply,
            crate::system::manager::manager_maintenance_status,
            crate::system::manager::manager_maintenance_start,
            crate::system::manager::manager_uninstall_readback,
            crate::system::manager::manager_tools,
            crate::system::manager::manager_popups,
            crate::system::manager::manager_associations,
            crate::system::manager::manager_smart_cleanup,
            crate::system::manager::manager_inventory,
            crate::system::manager::manager_connection,
            crate::system::manager::manager_startup,
            crate::system::manager::manager_shell,
            crate::system::manager::manager_scan,
            crate::system::manager::manager_scan_status,
            crate::system::manager::manager_scan_page,
            crate::system::manager::manager_scan_cancel,
            crate::system::manager::manager_save_volume_snapshot,
            crate::system::manager::manager_reveal,
            crate::system::manager::manager_preview,
            crate::system::manager::manager_apply,
            crate::system::manager::manager_receipts,
            crate::system::manager::manager_peaks,
            commands::sysinfo_cmd::get_resource_snapshot,
            commands::sysinfo_cmd::release_resource_view,
            commands::sysinfo_cmd::get_resource_history,
            commands::sysinfo_cmd::set_resource_history,
            commands::sysinfo_cmd::clear_resource_history,
            commands::sysinfo_cmd::export_resource_history_csv,
            commands::sysinfo_cmd::export_telemetry_csv,
            commands::vendor_cmd::vendor_service_state,
            commands::vendor_cmd::vendor_connect_service,
            commands::vendor_cmd::vendor_restart_service,
            commands::vendor_cmd::vendor_recover_service,
            commands::vendor_cmd::vendor_probe_fan,
            commands::vendor_cmd::vendor_probe_keyboard,
            commands::vendor_cmd::vendor_last_latency_ms,
            commands::vendor_cmd::vendor_fan_boost,
            commands::vendor_cmd::vendor_set_power_mode,
            commands::vendor_cmd::vendor_set_fan_table,
            commands::vendor_cmd::vendor_apply_fan_preset,
            commands::vendor_cmd::vendor_set_kb_timer,
            commands::vendor_cmd::vendor_set_kb_backlight,
            commands::hardware_cmd::set_power_mode,
            commands::hardware_cmd::set_fan_boost,
            commands::hardware_cmd::set_battery_limit,
            commands::hardware_cmd::switch_refresh_rate,
            commands::hardware_cmd::get_display_monitors,
            commands::charge_cmd::get_native_charge_state,
            commands::charge_cmd::apply_native_charge_policy,
            commands::gpu_cmd::get_gpu_driver_graphics_state,
            commands::gpu_cmd::set_gpu_driver_toggle,
            commands::gpu_cmd::set_gpu_driver_chill_fps,
            commands::gpu_cmd::set_gpu_driver_frtc_fps,
            commands::gpu_cmd::restore_gpu_driver_session,
            commands::hardware_cmd::get_display_policy,
            commands::usage_cmd::get_usage_settings,
            commands::usage_cmd::save_usage_settings,
            commands::usage_cmd::apply_usage_profile,
            commands::usage_cmd::set_windows_energy,
            commands::usage_cmd::get_battery_health,
            commands::hardware_cmd::set_display_monitor_refresh_rate,
            commands::hardware_cmd::set_auto_min_refresh_on_battery,
            commands::hardware_cmd::set_unlock_battery_power_limit,
            commands::hardware_cmd::get_display_brightness,
            commands::hardware_cmd::set_display_brightness,
            commands::hardware_cmd::get_miniled_support,
            commands::hardware_cmd::get_miniled_status,
            commands::hardware_cmd::set_miniled_status,
            system::screen_off::get_screen_off_mode,
            system::screen_off::turn_off_screen,
            commands::hardware_cmd::set_win_key_locked,
            commands::hardware_cmd::resize_window,
            commands::hardware_cmd::fit_mini_window_height,
            commands::hardware_cmd::toggle_maximize_window,
            commands::hardware_cmd::get_wake_window_mode,
            commands::hardware_cmd::set_wake_window_mode,
            commands::hardware_cmd::get_mini_auto_hide,
            commands::hardware_cmd::set_mini_auto_hide,
            commands::hardware_cmd::toggle_oem_service,
            commands::hardware_cmd::open_startup_settings,
            commands::hardware_cmd::start_water_cooler,
            commands::hardware_cmd::get_water_cooler_status,
            commands::hardware_cmd::set_water_cooler_speed,
            commands::hardware_cmd::set_water_cooler_strategy,
            commands::hardware_cmd::set_water_cooler_pump_thresholds,
            commands::hardware_cmd::set_water_cooler_led,
            commands::hardware_cmd::reconnect_water_cooler,
            commands::hardware_cmd::pair_water_cooler,
            commands::hardware_cmd::fill_water_cooler,
            commands::hardware_cmd::reset_water_cooler,
            commands::hardware_cmd::stop_water_cooler,
            commands::hardware_cmd::get_water_cooler_enabled,
            commands::hardware_cmd::set_water_cooler_enabled,
            commands::hardware_cmd::scan_water_cooler_devices,
            commands::hardware_cmd::select_water_cooler,
            commands::hardware_cmd::get_module_toggles,
            commands::hardware_cmd::set_module_enabled,
            commands::hardware_cmd::get_lighting_status,
            commands::hardware_cmd::get_lighting_state,
            commands::hardware_cmd::get_lighting_runtime_status,
            commands::hardware_cmd::apply_lighting_hardware_override,
            commands::hardware_cmd::get_lighting_hardware_override,
            commands::hardware_cmd::get_keyboard_hardware_info,
            commands::hardware_cmd::apply_keyboard_lighting,
            commands::hardware_cmd::apply_lightbar_lighting,
            commands::hardware_cmd::apply_hinge_lighting,
            commands::hardware_cmd::apply_four_zone_colors,
            commands::hardware_cmd::apply_logo_lighting,
            commands::hardware_cmd::set_lighting_sleep_timer,
            commands::hardware_cmd::trigger_lighting_welcome,
            commands::hardware_cmd::set_ceremony_enabled,
            commands::hardware_cmd::save_current_lighting_as_startup,
            commands::hardware_cmd::get_custom_brfx_list,
            commands::hardware_cmd::save_custom_brfx,
            commands::hardware_cmd::open_brfx_in_notepad,
            commands::hardware_cmd::apply_custom_brfx_script,
            commands::hardware_cmd::clear_custom_brfx_script,
            commands::hardware_cmd::set_custom_fx_text,
            commands::hardware_cmd::get_custom_fx_text,
            commands::hardware_cmd::get_keyboard_sleep_timeout,
            commands::hardware_cmd::set_keyboard_sleep_timeout,
            commands::hardware_cmd::get_app_config,
            commands::hardware_cmd::save_app_config,
            commands::hardware_cmd::get_device_switches,
            crate::system::background_awake::get_background_awake,
            crate::system::background_awake::get_background_awake_status,
            crate::system::background_awake::set_background_awake,
            commands::hardware_cmd::set_device_switch,
            commands::hardware_cmd::get_gpu_mode_info,
            commands::hardware_cmd::set_gpu_mode,
            commands::hardware_cmd::hot_switch_gpu_mode,
            commands::hardware_cmd::set_experimental_igpu_unlock,
            commands::hardware_cmd::get_cpu_freq_info,
            commands::hardware_cmd::set_cpu_freq_limit,
            commands::hardware_cmd::reset_cpu_freq_limit,
            commands::cpu_policy_cmd::get_cpu_policy,
            commands::cpu_policy_cmd::apply_cpu_policy,
            commands::cpu_policy_cmd::reset_cpu_policy_session,
            commands::hardware_cmd::set_cpu_safety_guard,
            commands::hardware_cmd::get_power_settings,
            commands::hardware_cmd::set_battery_mode,
            commands::hardware_cmd::set_battery_hardware_limit,
            commands::hardware_cmd::set_power_option,
            commands::hardware_cmd::set_sleep_guard_option,
            commands::hardware_cmd::set_master_sleep_guard,
            commands::hardware_cmd::set_sleep_auto_office,
            commands::hardware_cmd::get_custom_profile,
            commands::hardware_cmd::reset_custom_profile_to_defaults,
            commands::hardware_cmd::apply_custom_profile,
            commands::hardware_cmd::apply_fan_curve_live,
            commands::hardware_cmd::toggle_fan_isolated_output,
            commands::hardware_cmd::toggle_fan_ramp_rate,
            commands::hardware_cmd::toggle_fan_curve_control,
            commands::hardware_cmd::get_profiles_list,
            commands::hardware_cmd::get_default_builtin_presets,
            commands::hardware_cmd::get_active_profile_id,
            commands::hardware_cmd::set_active_profile_id,
            commands::hardware_cmd::save_profile_preset,
            commands::hardware_cmd::create_profile_preset,
            commands::hardware_cmd::reset_profile_preset,
            commands::hardware_cmd::heal_gpu_power_contract,
            commands::hardware_cmd::heal_cpu_power_contract,
            commands::hardware_cmd::rename_profile_preset,
            commands::hardware_cmd::delete_profile_preset,
            commands::hardware_cmd::open_profiles_folder,
            commands::hardware_cmd::import_profile_preset,
            commands::hardware_cmd::export_profile_preset,
            commands::hardware_cmd::apply_live_custom_tweak,
            commands::hardware_cmd::set_bld_fan_speed_cap,
            commands::hardware_cmd::get_gpu_tuning_capabilities,
            commands::hardware_cmd::get_bios_advanced_menu_status,
            commands::hardware_cmd::toggle_bios_advanced_menu,
            commands::hardware_cmd::reboot_computer,
            commands::hardware_cmd::get_log_status,
            commands::hardware_cmd::set_log_level,
            commands::hardware_cmd::set_log_filter,
            commands::hardware_cmd::open_log_file,
            commands::hardware_cmd::set_keyboard_engine,
            commands::hardware_cmd::set_streamer_fps,
            commands::hardware_cmd::set_auto_fallback_kb_on_battery,
            commands::hardware_cmd::get_auto_fallback_kb_on_battery,
            commands::hardware_cmd::get_model_profile_info,
            commands::hardware_cmd::get_models_file_path,
            commands::hardware_cmd::reload_model_profiles,
            commands::hardware_cmd::open_models_in_notepad,
            commands::hardware_cmd::export_models_json,
            commands::hardware_cmd::import_models_json,
            commands::hardware_cmd::open_user_data_dir,
            commands::hardware_cmd::clear_user_data_dir,
            commands::hardware_cmd::get_user_data_dir_info,
            commands::hardware_cmd::migrate_user_data_dir,
            updater::check_for_updates_cmd,
            updater::download_and_install_update_cmd,
            commands::hardware_cmd::open_plugins_dir,
            commands::hardware_cmd::get_custom_plugins,
            commands::hardware_cmd::set_custom_plugin_enabled,
            commands::hardware_cmd::start_plugin_service,
            commands::hardware_cmd::stop_plugin_service,
            commands::hardware_cmd::get_plugin_service_status,
            commands::hardware_cmd::get_plugin_host_capabilities,
            commands::hardware_cmd::open_external_url,
            commands::hardware_cmd::write_clipboard,
            commands::hardware_cmd::reload_plugins,
            commands::hardware_cmd::get_plugin_manifest,
            commands::hardware_cmd::set_plugin_enabled_unified,
            commands::hardware_cmd::uninstall_plugin,
            commands::hardware_cmd::install_plugin_from_url,
            commands::system_cmd::load_plugin_theme_css,
            commands::system_cmd::set_active_skin,
            commands::system_cmd::get_active_skin,
            commands::system_cmd::load_plugin_background_css,
            commands::system_cmd::set_active_background,
            commands::system_cmd::get_active_background,
            commands::system_cmd::load_plugin_html,
            commands::hardware_cmd::get_windows_power_schemes,
            commands::hardware_cmd::set_active_windows_power_scheme,
            commands::hardware_cmd::restore_official_power_plan,
            crate::system::osd_window::get_osd_config,
            crate::system::osd_window::set_osd_config,
            crate::system::osd_window::save_osd_config,
            crate::system::osd_window::trigger_osd_preview,
            crate::system::osd_window::show_osd_window,
            crate::system::osd_window::hide_osd_window,
            crate::system::boot_trace::get_boot_log,
            crate::system::boot_trace::frontend_ready,
            commands::hardware_cmd::get_display_tuning_state,
            commands::hardware_cmd::set_display_tuning_enabled,
            commands::hardware_cmd::apply_display_color_preset,
            commands::hardware_cmd::import_color_preset_content,
            commands::hardware_cmd::reset_display_tuning,
            commands::hardware_cmd::reset_color_preset_to_default,
            commands::hardware_cmd::get_color_calibration_state,
            commands::hardware_cmd::apply_color_profile,
            commands::hardware_cmd::set_color_calibration_enabled,
            commands::hardware_cmd::import_custom_color_profile,
            commands::hardware_cmd::delete_custom_color_profile,
            commands::hardware_cmd::export_device_diagnostic_report,
            commands::hardware_cmd::apply_gpu_tuning_state,
            commands::hardware_cmd::get_gpu_power_state_truth,
            commands::hardware_cmd::emergency_hard_unlock_gpu,
            crate::system::telemetry::report_window_visibility,
            crate::system::telemetry::get_telemetry_heartbeat_status,
            crate::system::widget_manager::open_custom_widget,
            crate::system::widget_manager::close_custom_widget,
            crate::system::widget_manager::get_running_widgets,
            crate::system::widget_manager::widget_ready,
            commands::shortcut_cmd::get_registered_shortcuts,
            commands::shortcut_cmd::register_custom_shortcut,
            commands::shortcut_cmd::unregister_custom_shortcut,
            commands::shortcut_cmd::trigger_shortcut_action,
            commands::raw_ec_cmd::get_raw_ec_capabilities,
            commands::raw_ec_cmd::raw_ec_read,
            commands::raw_ec_cmd::raw_ec_write,
            commands::raw_ec_cmd::raw_mailbox_invoke,
            commands::watcher_cmd::get_registered_watchers,
            commands::watcher_cmd::register_custom_watcher,
            commands::watcher_cmd::unregister_custom_watcher,
            commands::watcher_cmd::trigger_watcher_manual,
        ])
        .setup(move |app| {
            crate::system::boot_trace::open_primary_boot_log();
            if let Err(error) = crate::system::manager::activation::listen(app.handle(), !standard) {
                crate::log_warn!("STARTUP", "Hardware panel activation not available: {error}");
            }
            crate::system::background_awake::bind(app.handle());
            match app.path().app_local_data_dir() {
                Ok(dir) => crate::system::resources::start(dir.join("resource-history-v1")),
                Err(error) => crate::log_warn!("RESOURCES", "Resource history directory unavailable: {error}"),
            }
            openrevo_core::set_global_event_sink(Arc::new(TauriEventSink::new(app.handle().clone())));
            crate::system::boot_trace::boot_log("SETUP", "Tauri setup closure entered");

            // Asynchronously warm up in-memory hardware capability snapshot cache & VBIOS power limits (zero disk persistence)
            std::thread::spawn(|| {
                if crate::hal::platform_probe::is_ultrabook() {
                    crate::log_info!("MAIN", "[Hardware Probe] Ultrabook detected: skipping gaming dGPU limits & EC power preset probe.");
                    return;
                }
                crate::log_info!("MAIN", "[Hardware Probe] Warming up in-memory hardware capability snapshot cache...");
                let _ = crate::system::hardware_probe::get_hardware_snapshot_cached();
                let _ = crate::driver::gpu_bridge::query_nvidia_power_limits_static();
                let _ = crate::system::power_mode::refresh_factory_power_presets(true);
            });

            // Step 1: Ensure ACPI kernel driver & OEM static capability registry
            crate::system::boot_trace::boot_scope("Step 1: ACPI Driver Readiness", || {
                if standard || !crate::hal::platform_probe::needs_acpi_kernel_driver() {
                    crate::system::boot_trace::boot_log("DRIVER_OK", "Platform uses native WMI/driverless mailbox channel. Bypassing UWACPIDriver.sys.");
                } else if crate::driver::wmi_ec::is_acpi_driver_available() {
                    crate::system::boot_trace::boot_log("DRIVER_OK", "ACPI Driver (\\\\.\\ACPIDriver) is active and accessible (0ms fast path)");
                    let _ = crate::system::service_mgr::ensure_acpi_driver_ready();
                } else {
                    crate::system::boot_trace::boot_log("DRIVER_WARN", "ACPI Driver unavailable. Executing PnP self-healing (UWACPIDriver.sys)...");
                    crate::log_warn!("MAIN", "ACPI Driver unavailable on startup. Executing PnP self-healing synchronously to restore physical driver...");
                    let _ = crate::system::service_mgr::ensure_acpi_driver_ready();
                }
            });

            // Step 2: Initialize EC driver bridge
            let ec_instance: SharedEcBridge = crate::system::boot_trace::boot_scope("Step 2: EcBridge Auto-load", || {
                Arc::new(Mutex::new(EcBridge::auto_load()))
            });

            // Step 3: Initialize GPU telemetry bridge
            let gpu_instance: SharedGpuBridge = crate::system::boot_trace::boot_scope("Step 3: GpuBridge Telemetry", || {
                crate::driver::gpu_bridge::get_global_gpu()
            });

            // Step 4: Initialize ITE lighting manager
            let lighting_instance: crate::driver::ite_lighting::SharedIteLightingManager =
                crate::system::boot_trace::boot_scope("Step 4: IteLightingManager", || {
                    crate::driver::ite_lighting::get_global_lighting()
                });

            app.manage(Arc::clone(&ec_instance));
            app.manage(Arc::clone(&gpu_instance));
            app.manage(lighting_instance);

            let ec_for_tray = Arc::clone(&ec_instance);
            let ec_for_restore = Arc::clone(&ec_instance);
            let ec_for_wmi = Arc::clone(&ec_instance);
            let ec_for_watcher = Arc::clone(&ec_instance);
            let ec_for_power_listener = Arc::clone(&ec_instance);
            let ec_for_telemetry = Arc::clone(&ec_instance);
            let gpu_for_telemetry = Arc::clone(&gpu_instance);

            crate::system::actuator::UnifiedPowerActuator::global().bind_app_handle(app.handle().clone());
            crate::system::webview_orchestrator::WebviewOrchestrator::global().bind_app_handle(app.handle().clone());

            // Step 6.2: Initialize permanent keyboard hook (Caps Lock, Num Lock, Scroll Lock, Win Lock)
            crate::system::boot_trace::boot_scope("Step 6.2: Keyboard Hooks", || {
                crate::system::hooks::init_hooks(&app.handle());
            });

            // Step 6.3: Enqueue OSD overlay window into WebviewOrchestrator (active only after main window confirms ready)
            crate::system::boot_trace::boot_scope("Step 6.3: OSD Orchestrator Enqueue", || {
                crate::system::osd_window::init_osd_window(&app.handle());
            });

            // Step 6.4: Start dedicated Windows power event watcher (Sleep, Hibernate, Lid Close, Shutdown)
            crate::system::boot_trace::boot_scope("Step 6.4: Power Listener", || {
                crate::system::power_listener::init_power_event_watcher(ec_for_power_listener);
            });

            // Step 6.5: Start dedicated WMI ACPI event watcher for physical Q-Key mode switch and Fan Boost
            crate::system::boot_trace::boot_scope("Step 6.5: WMI ACPI Listener", || {
                if crate::hal::platform_probe::is_ultrabook() || !crate::hal::platform_probe::has_acpi_physical_key_events() {
                    crate::system::boot_trace::boot_log("LISTENER_BYPASS", "Ultrabook detected: AcpiTest_EventULong companion listener bypassed.");
                    return;
                }
                crate::driver::wmi_event_listener::start_wmi_event_listener(app.handle().clone(), ec_for_wmi);
            });

            // Step 6.6: Start dedicated Precision Touchpad registry listener for hardware Fn+F5 sync
            crate::system::boot_trace::boot_scope("Step 6.6: Touchpad Listener", || {
                crate::system::device_switches::start_touchpad_listener(app.handle().clone());
            });

            // Step 6.7: Start dedicated background watcher for external Bluetooth, Wi-Fi, and Camera state changes
            crate::system::boot_trace::boot_scope("Step 6.7: Hardware State Watcher", || {
                crate::system::device_switches::start_hardware_state_watcher(app.handle().clone(), ec_for_watcher);
            });

            // Step 6.8: Initialize display tuning engine
            crate::system::boot_trace::boot_scope("Step 6.8: Display Tuning", || {
                crate::system::display_tuning::init_display_tuning();
                crate::system::color_calibration::init_color_calibration();
            });

            // Step 6.9: Restore user configuration and hardware states from last session immediately
            if !standard {
                crate::system::power::spawn_hardware_state_restore(ec_for_restore);
            }

            // Step 6.10: Build and mount system tray menu and listeners
            let tray = crate::system::tray::build_tray(&app.handle(), ec_for_tray)?;
            app.manage(crate::system::tray::TrayKeeper(tray));

            // Step 6.11: Start adaptive dynamic telemetry heartbeat broadcaster
            crate::system::boot_trace::boot_scope("Step 6.11: Telemetry Heartbeat", || {
                crate::system::telemetry::start_telemetry_loop(
                    app.handle().clone(),
                    ec_for_telemetry,
                    gpu_for_telemetry,
                );
            });

            // Step 6.12: Enqueue enabled widget windows into WebviewOrchestrator for safe serial startup
            crate::system::boot_trace::boot_scope("Step 6.12: Widgets Orchestrator Enqueue", || {
                crate::system::widget_manager::restore_active_widgets_on_boot(&app.handle());
            });

            // Step 6.14: Initialize Universal Watcher Hub and auto-load plugin watchers
            crate::system::boot_trace::boot_scope("Step 6.14: Watcher Hub Initialization", || {
                crate::system::watcher_hub::init_watcher_hub(app.handle().clone());
                let _ = crate::commands::system_cmd::get_custom_plugins();
            });

            crate::system::boot_trace::boot_log("TRAY", "System tray mounted and listeners active");
            crate::system::boot_trace::record_stage0_ui_ready();

            Ok(())
        })
        .on_window_event(crate::system::window::handle_window_event)
        .build(tauri::generate_context!())
        .expect("error while building OpenRevo application")
        .run(move |app_handle, event| {
            if let tauri::RunEvent::Ready = &event {
                let background = std::env::args().any(|s| s.eq_ignore_ascii_case("--minimized"));
                if !background && std::env::args().any(|s| s.eq_ignore_ascii_case("--management")) {
                    crate::system::manager::request_inline(app_handle);
                    return;
                }
                let configured = !standard && crate::system::config::load_config().launch_visible;
                if recover_to_foreground || crate::system::window::should_show_on_launch(std::env::args().skip(1), configured) {
                    crate::system::window::request_main_window(app_handle, if standard { crate::system::window::MainWindowMode::Full } else { crate::system::window::MainWindowMode::Preferred });
                } else {
                    crate::system::boot_trace::boot_log("UI_DEFER", "Tray startup: main WebView deferred until explicitly opened");
                    crate::system::webview_orchestrator::WebviewOrchestrator::global().allow_secondary_windows();
                }
            }
            #[cfg(windows)]
            if let tauri::RunEvent::ExitRequested { code: None, api, .. } = &event {
                // A vanished last window must not take a tray application down.
                // Explicit tray Quit uses AppHandle::exit with a code.
                if app_handle.try_state::<TrayKeeper>().is_some() {
                    api.prevent_exit();
                }
            }
            if let tauri::RunEvent::Exit = event {
                crate::system::manager::activation::stop(app_handle);
                crate::system::background_awake::release();
                crate::system::manager::release_session_features();
                crate::system::resources::flush_on_exit();
                crate::hal::adlx::service::shutdown();
                let _ = crate::system::display_policy::follow_system();
                println!("[OpenRevo] Process exiting. Executing clean webview shutdown and hardware safety shutdown...");
                crate::system::webview_orchestrator::WebviewOrchestrator::global().safe_shutdown_all_subviews();
                if !standard { crate::system::tray::safe_hardware_shutdown_on_exit(); }
                crate::system::plugin_service::shutdown_all_plugin_services();
            }
        });
}
