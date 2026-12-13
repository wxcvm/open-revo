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
  assert.match(app, /activation::listen\(app\.handle\(\), true\)/);

  const recovery = desktop.slice(desktop.indexOf('fn recovery('), desktop.indexOf('#[cfg(test)]'));
  assert.match(recovery, /identifier\.push_str\("\.recovery"\)/);
  assert.match(recovery, /manager::manager_session,\s+manager::manager_health,\s+\]/);
  assert.doesNotMatch(recovery, /background_awake|resources::|hardware_panel/);
  assert.match(read('src/manager-entry.tsx'), /mode.get\('recovery'\) === '1' \? <RecoveryView/);
  const manager = read('src-tauri/src/system/manager/mod.rs');
  assert.match(manager, /standard-webview-root\.txt/);
  assert.match(manager, /if recovery \{ "recovery" \} else \{ "management" \}/);
  assert.match(manager, /if !session.hardware \{[\s\S]*?builder\.data_directory\(standard_webview_directory\(app, recovery\)\?\)/);
});

test('the standard-user entry registers no firmware, extension, or startup mutation IPC', () => {
  const standard = read('src-tauri/src/system/desktop_session.rs');
  const handlers = standard.slice(standard.indexOf('.invoke_handler('), standard.indexOf('.setup('));
  assert.match(handlers, /manager::manager_session/);
  assert.match(handlers, /manager::manager_hardware_service/);
  assert.match(handlers, /manager::manager_hardware_panel/);
  assert.match(handlers, /hardware_overview::manager_hardware_overview/);
  assert.match(handlers, /manager::manager_set_quick_control/);
  assert.match(handlers, /manager::manager_save_volume_snapshot/);
  assert.match(handlers, /background_awake::set_background_awake/);
  assert.doesNotMatch(handlers, /hardware_cmd|raw_ec_cmd|market_cmd|updater|widget_manager|autostart/);
  assert.doesNotMatch(standard, /spawn_hardware_state_restore|init_hooks\(|Auto-load|set_autostart/);
  const launch = read('src-tauri/src/lib.rs');
  const hardwareGate = launch.slice(launch.indexOf('Mode::Hardware'), launch.indexOf('fn run_hardware()'));
  assert.match(hardwareGate, /verify_interactive_account\(\).*wait_for_parent/s);
  assert.ok(hardwareGate.indexOf('wait_for_parent') < hardwareGate.indexOf('run_hardware()'));
  assert.match(standard, /\(Some\(true\), true\) => Mode::RefuseBackgroundElevation/);
  assert.match(standard, /\(None, _\) => Mode::RefuseUnverifiedToken/);
  assert.match(launch, /Mode::Management => desktop_session::run\(background\)/);
  const hardware = launch.slice(launch.indexOf('fn run_hardware()'));
  assert.ok(hardware.indexOf('.setup(') < hardware.indexOf('EcBridge::auto_load()'));
  assert.ok(hardware.indexOf('.plugin(single_instance_plugin)') < hardware.indexOf('.setup('));
});

test('the hardware switch is bound to the first-party visible manager and explicitly confirmed by Windows', () => {
  const manager = read('src-tauri/src/system/manager/mod.rs');
  const command = manager.slice(manager.indexOf('fn manager_hardware_panel'), manager.indexOf('fn manager_quick_controls'));
  assert.match(manager, /GetWindowThreadProcessId\(hwnd, Some\(&mut owner\)\)/);
  assert.match(manager, /owner == std::process::id\(\)/);
  assert.match(manager, /IsWindowVisible\(hwnd\)\.as_bool\(\)\s+&& !IsIconic\(hwnd\)\.as_bool\(\)/);
  assert.match(manager, /manager\.html\?view=hardware/);
  assert.match(command, /authorize\(&window, true\)\?/);
  assert.match(command, /hardware_already_running\(&identifier\)\?/);
  assert.match(command, /handoff::launch\(owner\)\?/);
  assert.match(command, /if !already_running \{\s+app\.exit\(0\)/);
  const handoff = read('src-tauri/src/system/manager/handoff.rs').split('#[cfg(test)]')[0];
  assert.match(handoff, /std::env::current_exe\(\)/);
  assert.match(handoff, /lpVerb: w!\("runas"\)/);
  assert.match(handoff, /win::creation\(parent\)\? != tag\.created/);
  assert.match(handoff, /WaitForSingleObject\(parent, EXIT_TIMEOUT_MS\)/);
  assert.doesNotMatch(handoff, /schtasks|CreateProcess|Command::new|Shell_TrayWnd/);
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
  assert.match(standard, /let \(awake, timed\) = super::tray::build_background_awake_items\(app\)/);
  assert.match(standard, /super::tray::handle_background_awake_event\(app, id\)/);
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
  for (const file of ['lib.rs', 'system/desktop_session.rs']) {
    const code = read(paths + file);
    assert.match(code, /manager::manager_uninstall_readback/);
    assert.match(code, /manager::manager_connection/);
  }
});
