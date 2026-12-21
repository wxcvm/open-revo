// Uses production hooks in a real browser; all hardware IPC is mocked.
const assert = require('node:assert/strict');
const { pathToFileURL } = require('node:url');
const path = require('node:path');
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');

(async () => {
  const root = path.resolve(__dirname, '..');
  const { createServer } = await import(pathToFileURL(path.join(root, 'node_modules/vite/dist/node/index.js')));
  const dev = await createServer({ root, optimizeDeps: { include: ['react', 'react-dom/client'] },
    server: { host: '127.0.0.1', port: 1431, strictPort: true, hmr: false } });
  let browser;
  try {
    await dev.listen();
    const html = await dev.transformIndexHtml('/fixture.html', `<!doctype html><html><body><div id="root"></div>
<script type="module">
import React from '/node_modules/.vite/deps/react.js';
import ReactDOM from '/node_modules/.vite/deps/react-dom_client.js';
import { useVendorControl, parseFanBoost } from '/src/state/vendorControl.ts';
import { SystemSettingsView } from '/src/components/SystemSettingsView.tsx';
import { ModeSelector } from '/src/components/ModeSelector.tsx';
import { MiniDrawer } from '/src/components/MiniDrawer.tsx';
import { PowerTuningView } from '/src/components/PowerTuningView.tsx';
import { SystemMonitorView } from '/src/components/SystemMonitorView.tsx';
import { BUILTIN_MODULE_SLOTS } from '/src/plugins/plugin_manifest.tsx';
const root = ReactDOM.createRoot(document.getElementById('root'));
function Fixture() {
  const control = useVendorControl('vendor_probe_fan', 'Fan/Status', parseFanBoost);
  window.control = control;
  return React.createElement('pre', null, JSON.stringify(control));
}
window.mount = () => root.render(React.createElement(React.StrictMode, null, React.createElement(Fixture)));
window.unmount = () => root.render(null);
window.mountNative = () => root.render(React.createElement(React.Fragment, null,
  React.createElement(SystemSettingsView, {
    status: {vendor_bus_selected:false},
    capabilities: {id:'mechrevo_xingyao_14_p916f_stx',form_factor:'thin_light',discrete_gpu:false,power_modes:['balance','turbo'], rgb_keyboard: {
      sleep_timeout_supported:true, timeout_options_seconds:[0,10,15,20,30,45,60,120,300,600,1200,1800,3600,7200,10800]}},
    osdConfig:{enabled:false,theme:'fade',scale:'1',position:'top-left'}, onUpdateOsdConfig(){},onToggleAutostart(){}
  }),
  React.createElement(ModeSelector, {currentMode:3,onSelectMode(){}, capabilities:{power_modes:['balance','turbo']}})
));
window.mountMini = () => root.render(React.createElement(MiniDrawer, {
  status:{power_mode:3,gpu_name:'AMD Radeon 880M',gpu_vram_mb:16020,gpu_vram_used_mb:2000,cpu_fan_rpm:3000,
    vendor_bus_selected:false,support_flags:{has_battery_limit:false},available_refresh_rates:[60,120],monitors:[]},
  capabilities:{id:'mechrevo_xingyao_14_p916f_stx',form_factor:'thin_light',discrete_gpu:false,
    power_modes:['balance','turbo'],battery_charge_limit:false,rgb_keyboard:{supported:false,sleep_timeout_supported:true,
      timeout_options_seconds:[0,10,15,20,30,45,60,120,300,600,1200,1800,3600,7200,10800]}},
  onSetPowerMode(){},onToggleFanBoost(){},onToggleBatteryLimit(){},onSwitchRefreshRate(){},onToggleWinKey(){},
  onToggleAutostart(){},async onToggleOemService(){},onExpandDashboard(){},onOpenSponsor(){},onMinimize(){},onClose(){}
}));
window.mountPower = () => root.render(React.createElement(PowerTuningView, {sleepModeName:'均衡'}));
window.mountMonitor = () => root.render(React.createElement(SystemMonitorView, {
  nativeControl:true, discreteGpu:false, status:{cpu_fan_rpm:3000,gpu_fan_rpm:2800,vendor_bus_selected:false,
    support_flags:{has_fan_boost:false},gpu_name:'AMD Radeon 880M',cpu_temp:52,gpu_temp:96,
    gpu_vram_mb:16000,gpu_vram_used_mb:2000,gpu_memory_usage_available:true}
}));
window.coolerVisible = supported => BUILTIN_MODULE_SLOTS.find(s=>s.id==='water').isVisible({
  status:{},isWaterCoolerEnabled:true,isCoolerConnected:false,capabilities:{water_cooling:supported}
});
window.mount();
</script></body></html>`);
    browser = await chromium.launch({ headless: true, executablePath: process.env.CHROMIUM_PATH });
    const page = await browser.newPage();
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.route('**/fixture.html', route => route.fulfill({ contentType: 'text/html', body: html }));
    await page.addInitScript(() => {
      const f = window.fixture = { calls: [], running: true, failProbe: true, failWrite: false, boost: false,
        deferConnect: false, deferProbe: false, probeReleases: [], selected:true, timer:600,
        failStats:false,failPowerWrite:false,power:{supports_battery_limit:false,supports_ec_power_options:false,
          battery_percent:65,is_ac_online:true,high_perf_scheme:false,sleep_auto_office:false,sleep_guard_enabled:false} };
      const callbacks = new Map(), listeners = new Map();
      let callbackId = 0;
      f.emitAutoProfile = (payload) => callbacks.get(listeners.get('usage-profile-applied'))?.({payload});
      f.emitTelemetry = (payload) => {
        const id = listeners.get('hardware-state-updated');
        callbacks.get(id)?.({payload});
      };
      window.__TAURI_INTERNALS__ = { transformCallback(callback) {
        callbacks.set(++callbackId,callback);return callbackId;
      }, async invoke(name, args) {
        f.calls.push(name);
        if (name === 'plugin:event|listen') {listeners.set(args.event,args.handler);return args.handler;}
        if (name === 'plugin:event|unlisten') {listeners.delete(args.event);return;}
        const state = () => ({ present: true, selected: f.selected, running: f.running, auto_start: true });
        if (name === 'get_usage_settings') return f.usage || null;
        if (name === 'get_display_policy') return {policy:'follow_system',paths:[{target_id:256,drr_enabled:true,virtual_hz:60}]};
        if (name === 'get_native_charge_state') return {matched:false,available:false};
        if (name === 'set_windows_energy') { if(f.usageFail) throw new Error('energy rejected'); f.usage.current_energy=args.mode; return; }
        if (name === 'save_usage_settings') {
          f.lastExpected=structuredClone(args.expected);
          if (f.failUsageSave) throw new Error('disk write rejected');
          f.usage=structuredClone(args.settings);
          f.power.automatic_usage_profile=!!(f.usage.auto_ac || f.usage.auto_battery);
          if(f.power.automatic_usage_profile) f.power.high_perf_scheme=false;
          return;
        }
        if (name === 'export_telemetry_csv') {
          f.exportedCsv=args.csv;
          if (f.exportError) throw new Error('save permission rejected');
          return f.exportPath || null;
        }
        if (name === 'apply_usage_profile') return f.usageFail
          ? {applied:[],failed:['firmware: readback rejected'],rollback_failed:[],restored:[],relinquished:[],
             unverified:['firmware: readback failed; value not verified or restored'],reverted:false}
          : {applied:['firmware','windows_energy'],failed:[],rollback_failed:[],restored:[],relinquished:[],unverified:[],reverted:false};
        if (name === 'get_battery_health') return [{instance:'battery0',designed_capacity:null,full_capacity:80690,cycles:null,charge_rate:6000,discharge_rate:0,charging:true,discharging:false,capacity_relative:0,remaining_capacity:78000}];
        if (name === 'get_system_stats') {
          if(f.deferStats) await new Promise(resolve => { f.releaseStats = resolve; });
          if(f.failStats) throw new Error('sensor unavailable');
          return null;
        }
        if (name === 'get_power_settings') return f.power;
        if (name === 'set_power_option') {
          if(f.failPowerWrite) throw new Error('power write rejected');
          f.power.high_perf_scheme=args.enable;return f.power;
        }
        if (name === 'get_keyboard_sleep_timeout') return f.timer;
        if (name === 'set_keyboard_sleep_timeout') {
          if (f.failWrite) throw new Error('native readback mismatch');
          f.timer = args.seconds; return;
        }
        if (name === 'vendor_service_state') return state();
        if (name === 'vendor_connect_service') {
          if (f.deferConnect) await new Promise(resolve => { f.releaseConnect = resolve; });
          return state();
        }
        if (name === 'vendor_recover_service') { f.running = true; return; }
        if (name === 'vendor_probe_fan') {
          if (f.deferProbe) await new Promise(resolve => f.probeReleases.push(resolve));
          if (f.failProbe) throw new Error('no confirmed reply');
        }
        if (name === 'vendor_fan_boost') {
          if (f.failWrite) throw new Error('write outcome unconfirmed');
          f.boost = !f.boost;
        }
        if (name.startsWith('vendor_')) return { messages: [{ topic: 'Fan/Status', payload: JSON.stringify({ FanBoostEnable: Number(f.boost) }) }], elapsed_ms: 8 };
        return null;
      } };
      window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {unregisterListener(){}};
    });
    await page.goto('http://127.0.0.1:1431/fixture.html');
    await page.waitForFunction(() => window.control?.service && !window.control.checking);
    assert.equal(await page.evaluate(() => window.fixture.calls.includes('vendor_recover_service')), false);
    console.log('PASS running backend: a missing reply does not trigger service recovery');

    await page.evaluate(() => { window.fixture.failProbe = false; void window.control.connect(); });
    await page.waitForFunction(() => window.control.snapshot && !window.control.busy);
    await page.evaluate(() => { window.fixture.failWrite = true; void window.control.write('vendor_fan_boost', {}); });
    await page.waitForFunction(() => window.control.error.includes('unconfirmed'));
    assert.equal(await page.evaluate(() => window.control.snapshot.value), false);
    console.log('PASS rejected write: last confirmed snapshot is retained, no false enabled state');

    await page.evaluate(() => {
      window.fixture.deferConnect = true;
      void window.control.connect(); void window.control.connect();
    });
    const before = await page.evaluate(() => window.fixture.calls.filter(x => x === 'vendor_probe_fan').length);
    await page.evaluate(() => window.unmount());
    await page.waitForFunction(() => !document.querySelector('pre'));
    await page.evaluate(() => window.fixture.releaseConnect());
    await page.waitForTimeout(700);
    assert.equal(await page.evaluate(() => window.fixture.calls.filter(x => x === 'vendor_probe_fan').length), before);
    assert.equal(await page.evaluate(() => window.fixture.calls.filter(x => x === 'vendor_connect_service').length), 2);
    console.log('PASS unmount during connect: no late hardware probe; duplicate clicks submit once');

    await page.evaluate(() => {
      window.fixture.deferConnect = false; window.fixture.failProbe = true;
      window.mount();
    });
    await page.waitForFunction(() => window.control && !window.control.checking && document.querySelector('pre'));
    await page.evaluate(() => { void window.control.connect(); });
    await page.waitForFunction(() => window.control.busy);
    await page.waitForTimeout(100);
    await page.evaluate(() => window.unmount());
    await page.waitForFunction(() => !document.querySelector('pre'));
    const stoppedAt = await page.evaluate(() => window.fixture.calls.length);
    await page.waitForTimeout(900);
    assert.equal(await page.evaluate(() => window.fixture.calls.length), stoppedAt);
    console.log('PASS unmount during readiness retry: polling stops instead of running for 15 seconds');

    await page.evaluate(() => { window.fixture.running = false; window.fixture.failProbe = false; window.mount(); });
    await page.waitForFunction(() => window.control.snapshot && !window.control.checking && document.querySelector('pre'));
    await page.evaluate(() => {
      window.fixture.usage={supported:true,profiles:[{id:'office',name:'Office fixture',native_mode:2,energy_mode:'balanced',brightness:null,keyboard_timeout:null,refresh_hz:null}],auto_ac:null,auto_battery:null,current_energy:'balanced',effective_energy:'balanced',on_ac:true,current_native_mode:2};
      window.mountPower();
    });
    await page.getByRole('button',{name:'Office fixture',exact:true}).waitFor();
    const energy=page.getByRole('combobox',{name:'Windows 能源模式',exact:true});
    await energy.selectOption('efficiency');
    await page.waitForFunction(()=>window.fixture.usage.current_energy==='efficiency');
    await page.getByText('当前供电：已接通电源；实际生效：平衡。', {exact:true}).waitFor();
    await page.getByRole('status').filter({hasText:'Windows 所选模式与实际生效不同'}).waitFor();
    assert.equal(await energy.inputValue(),'efficiency');
    await page.evaluate(() => {
      window.fixture.usage.on_ac = false;
      window.fixture.usage.effective_energy = 'efficiency';
      window.fixture.emitAutoProfile({ applied:['windows_energy'], failed:[], rollback_failed:[] });
    });
    await page.getByText('当前供电：使用电池；实际生效：最佳能效。', {exact:true}).waitFor();
    assert.equal(await page.getByRole('status').filter({hasText:'Windows 所选模式与实际生效不同'}).count(),0);
    console.log('PASS AC/DC scene event: effective energy is separate from the selected override');
    await page.getByRole('button',{name:'Office fixture',exact:true}).click();
    await page.getByRole('status').filter({hasText:'已应用 Office fixture'}).waitFor();
    await page.evaluate(()=>{window.fixture.usageFail=true;});
    await page.getByRole('button',{name:'Office fixture',exact:true}).click();
    await page.getByRole('status').filter({hasText:'应用失败'}).waitFor();
    const failedText = await page.getByRole('status').filter({hasText:'应用失败'}).innerText();
    assert.ok(failedText.includes('无法确认当前值'), `unknown readback must be surfaced: ${failedText}`);
    assert.ok(!failedText.includes('已恢复原设置') && !failedText.includes('已回读确认恢复原值'),
      `failed apply must not claim recovery: ${failedText}`);
    console.log('PASS usage profiles: independent energy selection and truthful failed apply');
    await page.getByRole('button',{name:'编辑场景',exact:true}).click();
    await page.getByRole('textbox',{name:'office 名称',exact:true}).fill('Edited fixture');
    assert.equal(await page.getByRole('button',{name:'Edited fixture',exact:true}).isDisabled(),true);
    await page.getByRole('button',{name:'保存配置',exact:true}).click();
    await page.getByRole('status').filter({hasText:'场景配置已保存'}).waitFor();
    assert.equal(await page.getByRole('button',{name:'Edited fixture',exact:true}).isEnabled(),true);
    assert.equal(await page.getByRole('combobox',{name:'插电场景',exact:true}).inputValue(),'');
    console.log('PASS profile editing: save does not apply hardware; automation defaults off');
    await page.getByRole('textbox',{name:'office 名称',exact:true}).fill('Draft fixture');
    await page.evaluate(()=>{window.fixture.usageFail=false;window.fixture.failUsageSave=true;});
    await page.getByRole('combobox',{name:'Windows 能源模式',exact:true}).selectOption('efficiency');
    await page.getByRole('status').filter({hasText:'Windows 所选模式已回读'}).waitFor();
    assert.equal(await page.getByRole('textbox',{name:'office 名称',exact:true}).inputValue(),'Draft fixture');
    await page.getByRole('button',{name:'保存配置',exact:true}).click();
    await page.getByRole('status').filter({hasText:'disk write rejected'}).waitFor();
    assert.equal(await page.getByRole('textbox',{name:'office 名称',exact:true}).inputValue(),'Draft fixture');
    assert.equal(await page.getByRole('button',{name:'保存配置',exact:true}).isEnabled(),true);
    assert.equal(await page.evaluate(()=>window.fixture.lastExpected.profiles[0].name),'Edited fixture');
    await page.evaluate(()=>{window.fixture.failUsageSave=false;});
    await page.getByRole('button',{name:'复制 Draft fixture'}).click();
    const acScene=page.getByRole('combobox',{name:'插电场景',exact:true});
    await acScene.selectOption({label:'Draft fixture 副本'});
    await page.getByRole('button',{name:'移除 Draft fixture 副本'}).click();
    assert.equal(await acScene.inputValue(),'');
    await page.getByRole('button',{name:'放弃草稿并重新读取'}).click();
    await page.getByRole('status').filter({hasText:'已重新读取已保存的场景'}).waitFor();
    assert.equal(await page.getByRole('textbox',{name:'office 名称',exact:true}).inputValue(),'Edited fixture');
    console.log('PASS scene draft: survives energy change and failed save, duplicate/remove clears automation, reload restores saved data');
    await page.getByRole('button',{name:'读取／刷新',exact:true}).click();
    await page.getByText('80.7 Wh',{exact:true}).waitFor();
    await page.getByText('6.0 W',{exact:true}).waitFor();
    const battery=page.locator('.usage-battery');
    assert.equal(await battery.getByText('未提供',{exact:true}).count(),4);
    console.log('PASS battery health: unsupported capacity/cycles stay unknown, real units retained');
    assert.deepEqual(errors, []);
    console.log('PASS StrictMode remount: new lifetime receives its own snapshot and releases pending state');

    const probes = await page.evaluate(() => window.fixture.calls.filter(x => x === 'vendor_probe_keyboard').length);
    const serviceChecks = await page.evaluate(() => window.fixture.calls.filter(x => x === 'vendor_service_state').length);
    await page.evaluate(() => {
      window.fixture.selected=false; window.fixture.running=false; window.fixture.failWrite=false;
      window.mountNative();
    });
    const timer = page.getByLabel('原生背光休眠延时');
    await page.waitForFunction(() => document.querySelector('[aria-label="原生背光休眠延时"]')?.value === '600');
    assert.equal(await timer.locator('option').count(), 15);
    await timer.selectOption('1200');
    await page.getByText('通过原生 WMI 直接设置，无需官方后台；已回读 20 分钟').waitFor();
    await page.evaluate(() => {window.fixture.failWrite=true;});
    await timer.selectOption('15');
    await page.getByRole('alert').filter({hasText:'native readback mismatch'}).waitFor();
    assert.equal(await timer.inputValue(), '1200');
    assert.equal(await page.evaluate(() => window.fixture.calls.filter(x => x === 'vendor_probe_keyboard').length), probes);
    assert.equal(await page.evaluate(() => window.fixture.calls.filter(x => x === 'vendor_service_state').length), serviceChecks);
    assert.equal(await page.getByText('解除离电限制',{exact:true}).count(),0);
    assert.equal(await page.getByRole('button', {name:/办公/}).count(), 0);
    console.log('PASS native UI: 15 timeout options, confirmed values only, two physical modes, no OEM probes');
    await page.evaluate(() => {window.fixture.timer=600; window.fixture.failWrite=false; window.mountMini();});
    const miniTimer = page.getByLabel('迷你面板原生背光延时');
    await page.waitForFunction(() => document.querySelector('[aria-label="迷你面板原生背光延时"]')?.value === '600');
    assert.equal(await page.locator('[data-slot="battery"]').count(), 0);
    assert.equal(await miniTimer.locator('option').count(), 15);
    await miniTimer.selectOption('1200');
    await page.waitForFunction(() => !document.querySelector('[aria-label="迷你面板原生背光延时"]').disabled);
    await page.evaluate(() => {window.fixture.failWrite=true;});
    await miniTimer.selectOption('15');
    await page.getByRole('alert').filter({hasText:'native readback mismatch'}).waitFor();
    assert.equal(await miniTimer.inputValue(),'1200');
    assert.equal(await page.evaluate(() => window.fixture.calls.filter(x => x === 'get_lighting_status' || x === 'get_keyboard_hardware_info').length),0);
    console.log('PASS mini UI: unsupported charging controls hidden; native timer has all presets and rejects false success');

    await page.evaluate(() => {window.mountPower();});
    await page.getByText('Windows 电源策略与实时电池状态').waitFor();
    assert.equal(await page.getByText('来电自动开机 (AC Recovery)',{exact:true}).count(),0);
    assert.equal(await page.getByText('关机下使用USB给电',{exact:true}).count(),0);
    assert.equal(await page.getByText('长效模式',{exact:true}).count(),0);
    await page.getByText('睡眠前切换均衡模式',{exact:true}).waitFor();
    await page.evaluate(() => {window.fixture.failPowerWrite=true;});
    await page.getByText('高性能电源模式',{exact:true}).click();
    await page.getByRole('alert').filter({hasText:'power write rejected'}).waitFor();
    const powerSwitch=page.getByText('高性能电源模式',{exact:true}).locator('xpath=../../..').getByRole('switch');
    assert.equal(await powerSwitch.getAttribute('aria-checked'),'false');
    const initialPowerWrites=await page.evaluate(()=>window.fixture.calls.filter(x=>x==='set_power_option').length);
    await powerSwitch.focus();
    await powerSwitch.press('Space');
    await page.getByRole('alert').filter({hasText:'power write rejected'}).waitFor();
    assert.equal(await page.evaluate(()=>window.fixture.calls.filter(x=>x==='set_power_option').length),initialPowerWrites+1);
    console.log('PASS power page: native unsupported EC/charge controls removed; Windows policy remains; failed write stays off');

    await page.evaluate(() => {window.fixture.power.supports_battery_limit=true;window.fixture.power.supports_ec_power_options=true;window.mountMini();});
    await miniTimer.waitFor();
    await page.evaluate(() => window.mountPower());
    await page.getByText('来电自动开机 (AC Recovery)',{exact:true}).waitFor();
    await page.getByText('长效模式',{exact:true}).waitFor();
    console.log('PASS other models: supported hardware controls retained');

    const checksBeforeMonitor=await page.evaluate(() => window.fixture.calls.filter(x=>x==='vendor_service_state').length);
    await page.evaluate(() => {window.fixture.failStats=true;window.fixture.deferStats=true;window.mountMonitor();});
    await page.waitForFunction(() => typeof window.fixture.releaseStats === 'function');
    await page.waitForTimeout(1450);
    assert.equal(await page.evaluate(() => window.fixture.calls.filter(x=>x==='get_system_stats').length),1);
    await page.evaluate(() => {window.fixture.deferStats=false;window.fixture.releaseStats();});
    await page.getByText('存储采样不可用',{exact:true}).waitFor();
    await page.getByText('3000 RPM',{exact:true}).waitFor();
    assert.equal((await page.locator('body').innerText()).includes('6000 RPM'),false);
    assert.equal((await page.locator('body').innerText()).includes('299.0'),false);
    assert.equal(await page.evaluate(() => window.fixture.calls.filter(x=>x==='vendor_service_state').length),checksBeforeMonitor);
    await page.getByText('原生 WMI · 无需官方后台',{exact:true}).waitFor();
    assert.match(await page.getByText('96 °C',{exact:true}).getAttribute('class'),/is-hot/);
    assert.match(await page.getByText('52 °C',{exact:true}).getAttribute('class'),/is-ok/);
    await page.getByText('共享显存',{exact:true}).waitFor();
    console.log('PASS monitor: no OEM polling, fabricated demo storage or unverified fan maximum');
    console.log('PASS monitor: slow IPC single-flight, independent GPU temperature tone and UMA usage');
    const trace = page.getByRole('region',{name:'性能记录'});
    await trace.getByRole('button',{name:'开始记录'}).click();
    await page.waitForFunction(() => window.fixture.calls.includes('plugin:event|listen'));
    await page.evaluate(() => {
      window.fixture.emitTelemetry({is_mock:true, cpu_usage:99});
      window.fixture.emitTelemetry({cpu_usage:20,cpu_temp:52,gpu_usage:10,gpu_name:'AMD Radeon',gpu_temp:55});
    });
    await trace.getByText(/1\/600 个采样/).waitFor();
    await trace.getByRole('button',{name:'停止记录'}).click();
    await trace.getByRole('button',{name:'导出 CSV'}).click();
    await trace.getByRole('status').filter({hasText:'已取消保存'}).waitFor();
    assert.match(await page.evaluate(()=>window.fixture.exportedCsv),/,1,20,10,52,55,/);
    await page.evaluate(()=>{window.fixture.exportError=true;});
    await trace.getByRole('button',{name:'导出 CSV'}).click();
    await trace.getByRole('status').filter({hasText:'save permission rejected'}).waitFor();
    await trace.getByText(/1\/600 个采样/).waitFor();
    await page.evaluate(()=>{window.fixture.exportError=false;window.fixture.exportPath='D:/notes/trace.csv';});
    await trace.getByRole('button',{name:'导出 CSV'}).click();
    await trace.getByRole('status').filter({hasText:'已保存：D:/notes/trace.csv'}).waitFor();
    console.log('PASS telemetry recording: ignores demo, preserves history on cancel and failure, displays confirmed save path');
    assert.equal(await page.evaluate(() => window.coolerVisible(false)),false);
    assert.equal(await page.evaluate(() => window.coolerVisible(true)),true);
    console.log('PASS cooling capabilities: stale enabled preference cannot expose unsupported hardware; supported models retained');
    assert.deepEqual(errors, []);
  } finally {
    await browser?.close();
    await dev.close();
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
