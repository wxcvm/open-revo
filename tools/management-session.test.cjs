const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const read = name => fs.readFileSync(path.resolve(__dirname, '..', name), 'utf8');

test('Windows manifests inherit the shell token and have no auto-start plugin', () => {
  const manifest = read('src-tauri/build.rs');
  assert.match(manifest, /requestedExecutionLevel level="asInvoker" uiAccess="false"/);
  assert.doesNotMatch(manifest, /level="(?:requireAdministrator|highestAvailable)"/);
  assert.doesNotMatch(read('src-tauri/Cargo.toml'), /tauri-plugin-autostart/);
  assert.doesNotMatch(read('src-tauri/capabilities/default.json'), /autostart:/);
});

test('the opt-in installer uses Program Files without changing the app manifest', () => {
  const base = JSON.parse(read('src-tauri/tauri.conf.json'));
  const setup = JSON.parse(read('src-tauri/tauri.installer.conf.json'));
  assert.equal(base.bundle.active, false);
  assert.equal(setup.bundle.active, true);
  assert.deepEqual(setup.bundle.targets, ['nsis']);
  assert.deepEqual(setup.bundle.windows.nsis, { installMode: 'perMachine', installerHooks: 'installer/hooks.nsh' });
  assert.equal(setup.bundle.resources['target/release/openrevo-hardware.exe'], 'openrevo-hardware.exe');
  const hooks = read('src-tauri/installer/hooks.nsh');
  assert.match(hooks, /NSIS_HOOK_PREUNINSTALL\s+!insertmacro RemoveHardwareService/);
  assert.match(hooks, /NSIS_HOOK_POSTINSTALL\s+!insertmacro CheckProtectedDirectory/);
  assert.match(hooks, /create OpenRevoHardware type= own start= auto/);
  assert.match(read('.github/workflows/release.yml'), /run: pnpm tauri:installer/);
  const cargo = read('src-tauri/Cargo.toml').replace(/\r\n/g, '\n');
  assert.match(cargo, /^autobins = false$/m);
  assert.equal((cargo.match(/^\[\[bin\]\]$/gm) ?? []).length, 1);
  assert.match(cargo, /\[\[bin\]\]\s+name = "open-revo"/);
  for (const name of ['ble_probe', 'hardware_probe', 'lighting_probe', 'streamer_probe']) {
    assert.ok(cargo.includes('[[example]]\nname = "' + name + '"'));
    assert.ok(fs.existsSync(path.resolve(__dirname, '../src-tauri/examples', name + '.rs')));
    assert.ok(!fs.existsSync(path.resolve(__dirname, '../src-tauri/src/bin', name + '.rs')));
  }
});

test('ordinary startup never elevates, and a stuck owner routes to a separate read-only window', () => {
  const start = read('src-tauri/src/system/manager/activation.rs').split('#[cfg(test)]')[0];
  const desktop = read('src-tauri/src/system/desktop_session.rs');
  const app = read('src-tauri/src/lib.rs');
  assert.match(desktop, /wants_hardware\(std::env::args_os\(\)\.skip\(1\)\)/);
  assert.match(start, /Ok\(None\) => return Startup::Standard/);
  assert.match(start, /_ if background => return Startup::Handled/);
  assert.match(start, /SMTO_ABORTIFHUNG \| SMTO_BLOCK, 250/);
  assert.match(start, /return responsive\(window\);/);
  assert.match(start, /same_desktop_process\(process\)\?/);
  assert.match(start, /process_is_elevated\(process\)\?/);
  assert.match(start, /OpenEventW\(EVENT_MODIFY_STATE/);
  assert.match(start, /request_main_window\(&window, MainWindowMode::Preferred\)/);
  assert.doesNotMatch(start, /handoff::launch|runas|ChangeWindowMessageFilter|SendMessageW|ShellExecuteExW|schtasks|Command::new/);
  assert.match(app, /activation::listen\(app\.handle\(\), !standard\)/);

  const recovery = desktop.slice(desktop.indexOf('fn recovery('), desktop.indexOf('#[cfg(test)]'));
  assert.match(recovery, /identifier\.push_str\("\.recovery"\)/);
  assert.match(recovery, /manager::manager_session,\s+manager::manager_health,\s+\]/);
  assert.doesNotMatch(recovery, /background_awake|resources::|hardware_panel/);
  assert.match(read('src/manager-entry.tsx'), /mode.get\('recovery'\) === '1' \? <RecoveryView/);
  const manager = read('src-tauri/src/system/manager/mod.rs');
  assert.match(manager, /standard-webview-root\.txt/);
  assert.match(manager, /if recovery \{ "recovery" \} else \{ "management" \}/);
  assert.match(manager, /on_navigation\(is_recovery_page\)/);
  assert.match(read('src-tauri/src/system/window.rs'), /root.join\("dashboard"\)/);
});

test('ordinary launch and tray use the original panel without a UAC handoff', () => {
  const desktop = read('src-tauri/src/system/desktop_session.rs');
  const app = read('src-tauri/src/lib.rs');
  assert.match(desktop, /STANDARD.store\(true, Ordering::Release\);\s*crate::run_hardware\(\)/);
  assert.match(app, /hardware: !standard/);
  assert.match(app, /if standard \|\| !crate::hal::platform_probe::needs_acpi_kernel_driver/);
  assert.match(app, /if !standard \{\s*crate::system::power::spawn_hardware_state_restore/);
  assert.match(app, /verify_interactive_account\(\)/);
  assert.match(desktop, /\(Some\(true\), true\) => Mode::RefuseBackgroundElevation/);
  assert.match(desktop, /\(None, _\) => Mode::RefuseUnverifiedToken/);
  assert.match(read('package.json'), /tauri build --features custom-protocol --config/);
  for (const code of [app, desktop, read('src-tauri/src/system/manager/mod.rs')]) {
    assert.doesNotMatch(code, /handoff::launch|runas|schtasks|manager_hardware_panel/);
  }
  assert.match(read('src-tauri/src/hal/xingyao.rs'), /openrevo_hardware::request\(action\)/);
  assert.match(read('src-tauri/src/commands/charge_cmd.rs'), /openrevo_hardware::Action::Charge/);
});

test('management tab stays in first-party main and never launches a new shell', () => {
  const manager = read('src-tauri/src/system/manager/mod.rs');
  const dashboard = read('src/components/FullDashboard.tsx');
  assert.match(manager, /GetWindowThreadProcessId\(hwnd, Some\(&mut owner\)\)/);
  assert.match(manager, /owner == std::process::id\(\)/);
  assert.match(manager, /IsWindowVisible\(hwnd\)\.as_bool\(\)\s*&& !IsIconic\(hwnd\)\.as_bool\(\)/);
  assert.match(manager, /is_main_page\(&url\)/);
  assert.match(manager, /emit_to\("main", "openrevo-inline-manager"/);
  assert.doesNotMatch(manager, /manager\.html\?view=hardware|OpenRevo 管理中心/);
  assert.match(dashboard, /<ManagerApp active=\{activeTab === 'manager'\}/);
  assert.doesNotMatch(dashboard, /open_pc_manager/);
  assert.match(read('src-tauri/src/system/tray.rs'), /"manager-open" => super::desktop_session::request_management/);
});

test('boot, logging, and power restore contain no code to regenerate a removed startup task', () => {
  const settings = read('src-tauri/src/system/autostart.rs');
  assert.match(settings, /ms-settings:startupapps/);
  assert.doesNotMatch(settings, /schtasks|HighestAvailable|RegSetValue|std::process::Command/);
  for (const name of ['lib.rs', 'commands/system_cmd.rs', 'system/power/mod.rs']) {
    assert.doesNotMatch(read('src-tauri/src/' + name), /sync_autostart_target_path|set_autostart_enabled/);
  }
});

test('both tray modes share a task-neutral system-only request', () => {
  const awake = read('src-tauri/src/system/background_awake.rs').split('#[cfg(test)]')[0];
  const tray = read('src-tauri/src/system/tray.rs');
  const standard = read('src-tauri/src/system/desktop_session.rs');
  assert.match(awake, /const REASON: &str = "OpenRevo Background Awake";/);
  assert.match(awake, /PowerSetRequest\(handle, PowerRequestSystemRequired\)/);
  assert.doesNotMatch(awake, /ARTEX|PowerRequestDisplayRequired|SetThreadExecutionState/);
  assert.match(tray, /let \(background_awake_item, timed_awake\) = build_background_awake_items\(app\)/);
  assert.match(standard, /crate::run_hardware/);
  assert.match(tray, /handle_background_awake_event/);
});

test('all screen-off entries go through the same standby capability check', () => {
  const screen = read('src-tauri/src/system/screen_off.rs').split('#[cfg(test)]')[0];
  assert.match(screen, /Some\(SleepCapabilities\s*\{\s*modern: false,\s*classic_s3: true,?\s*\}\)\s*=>\s*ScreenOffMode::MonitorPowerOff/);
  assert.match(screen, /_ => ScreenOffMode::Blank/);
  assert.match(screen, /ScreenOffMode::Blank => toggle_blank\(\)/);
  assert.match(screen, /ScreenOffMode::MonitorPowerOff => power_off_classic_monitor\(\)/);
  assert.doesNotMatch(screen, /HWND_BROADCAST|BlockInput|PowerWrite/);
  const caller = name => read('src-tauri/src/' + name);
  assert.match(caller('system/shortcuts/dispatcher.rs'), /ShortcutAction::MonitorOff\s*=>\s*\{\s*crate::system::screen_off::request_from_shell\(&app\)/);
  assert.match(caller('system/tray.rs'), /"turn_off_screen" => super::screen_off::request_from_shell\(app\)/);
  for (const file of ['system/tray.rs', 'system/switches/mod.rs', 'system/switches/watcher.rs', 'system/shortcuts/dispatcher.rs']) {
    assert.doesNotMatch(caller(file), /SC_MONITORPOWER|BlockInput|ES_AWAYMODE_REQUIRED/);
  }
});

test('desktop uninstall never hands a WebView command to an elevated shell', () => {
  const paths = 'src-tauri/src/';
  const desktop = read(paths + 'system/manager/desktop_apps.rs').split('#[cfg(test)]')[0];
  const win = read(paths + 'system/manager/win.rs');
  const entry = read(paths + 'lib.rs');
  assert.match(desktop, /select\(&before\.key,\s*Some\(&before\.registration\.name\)\)/);
  assert.match(desktop, /fn start_verified_image[\s\S]*?win::current_elevated\(\)\?[\s\S]*?ShellExecuteExW/);
  assert.match(desktop, /fn helper_entry[\s\S]*?confirm_then_dispatch\(0,\s*&target\)/);
  assert.match(win, /run_desktop_uninstaller_helper[\s\S]*?same_account\(token\.0[\s\S]*?TokenPrimary[\s\S]*?CreateProcessWithTokenW/);
  assert.ok(entry.indexOf('desktop_uninstaller_helper()') < entry.indexOf('desktop_session::entry()'));
  for (const file of ['lib.rs']) {
    const code = read(paths + file);
    assert.match(code, /manager::manager_uninstall_readback/);
    assert.match(code, /manager::manager_connection/);
  }
});
