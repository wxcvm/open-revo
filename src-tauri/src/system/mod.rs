pub mod autostart;
#[cfg(windows)]
pub(crate) mod desktop_session;
pub mod background_awake;
pub mod config;
pub mod display;
pub(crate) mod screen_off;
pub mod hooks;
pub mod process;
pub mod service_mgr;
pub mod device_switches;
pub mod switches;
pub mod cpu_monitor;
pub mod cpu_policy;
#[cfg(target_os = "windows")]
pub mod cpu_policy_win;
pub mod power_listener;
pub mod power_mode;
pub mod power;
pub mod logger;
pub mod hardware_probe;
#[cfg(windows)]
pub mod manager;
pub mod model_engine;
pub mod osd_window;
pub mod display_tuning;
pub mod color_calibration;
pub mod boot_trace;
pub mod actuator;
pub mod tray;
pub mod window;
pub mod telemetry;
pub mod sysinfo;
pub mod resources;
pub mod gpu_engine;
pub mod gpu_telemetry;
pub mod vendor_bus;
pub mod widget_manager;
pub mod webview_orchestrator;
pub mod takeover;
pub mod plugin_service;
pub mod shortcuts;
pub mod raw_gateway;
pub mod watcher_hub;

pub mod display_policy;

pub mod battery;

pub mod windows_energy;

pub mod usage_txn;
mod battery_awake;
