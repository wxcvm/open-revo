// Real ProtectionSwitchPanel React flow with deterministic Tauri IPC responses.
const assert = require('node:assert/strict');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');

(async () => {
  const root = path.resolve(__dirname, '..');
  const { createServer } = await import(pathToFileURL(path.join(root, 'node_modules/vite/dist/node/index.js')));
  const server = await createServer({ root, server: { host: '127.0.0.1', port: 1443, strictPort: true, hmr: false }, logLevel: 'silent' });
  let browser;
  try {
    await server.listen();
    browser = await chromium.launch({ headless: true, executablePath: process.env.CHROMIUM_PATH });
    const p = await browser.newPage({ viewport: { width: 1050, height: 760 } });
    const errors = [];
    p.on('pageerror', e => errors.push(e.message));
    await p.addInitScript(() => {
      const time = Date.now();
      const service = (name, exists, start, original) => ({ name, exists, start, original_start: original });
      let tamper = false;
      const base = () => ({
        supported: true, elevated: false, tamper_protected: tamper,
        antivirus_enabled: true, realtime_enabled: true, windefend_running: true, running_mode: 'Normal',
        policy_antivirus: false, policy_realtime: false, policy_configured: false,
        services: [service('WinDefend', true, 2, null), service('WdNisSvc', true, 3, null), service('Sense', false, null, null)],
        services_disabled: false, managed: false, backup_present: false, backup_ms: null,
        status: 'enabled', reboot_required: false, problem: null, checked_ms: time,
      });
      const disabled = () => ({
        ...base(), tamper_protected: false, antivirus_enabled: false, realtime_enabled: false,
        policy_antivirus: true, policy_realtime: true, policy_configured: true,
        services: [service('WinDefend', true, 4, 2), service('WdNisSvc', true, 4, 3), service('Sense', false, null, null)],
        services_disabled: true, managed: true, backup_present: true, backup_ms: time,
        status: 'disabled', reboot_required: true,
      });
      let sw = base();
      window.calls = [];
      window.__setProtectionTamper = value => { tamper = value; sw = base(); };
      window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
      window.__TAURI_INTERNALS__ = { transformCallback: () => 1, metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } }, invoke: async (cmd, args) => {
        window.calls.push([cmd, args]);
        switch (cmd) {
          case 'manager_session': return { hardware: false, recovery: null };
          case 'manager_health': return { time_ms: time, memory: { visible: 32 * 2 ** 30, available: 18 * 2 ** 30, load: 45 }, antivirus: 'good', firewall: 'good', volumes: [] };
          case 'manager_inventory': return { updates: [], warnings: [] };
          case 'manager_protection': return { enabled: sw.antivirus_enabled, realtime: sw.realtime_enabled, mode: 'Normal', version: '1.0.0',
            signature_ms: time, quick_start_ms: null, quick_end_ms: null, full_start_ms: null, full_end_ms: null, threats: [], warning: null };
          case 'manager_maintenance_status': return null;
          case 'manager_protection_switch_state': return sw;
          case 'manager_protection_switch_apply': {
            if (args.action === 'disable') {
              if (sw.tamper_protected === true) throw 'Windows 篡改防护正在开启';
              sw = disabled();
              return { action: 'disable', changed: ['防病毒策略 DisableAntiVirus = 1', '服务 WinDefend 启动类型 = 4（禁用）'],
                warnings: ['服务 WinDefend 启动类型写入后回读为 2（自动），可能被 Windows 保护机制忽略。'], verified: true,
                reboot_required: true, fallback_used: false, state: sw };
            }
            if (args.action === 'restore') {
              sw = base();
              return { action: 'restore', changed: ['还原 防病毒策略 DisableAntiVirus', '还原 服务 WinDefend 启动类型'], warnings: [],
                verified: true, reboot_required: false, fallback_used: false, state: sw };
            }
            throw new Error('Unexpected switch action');
          }
          default: throw new Error('Unexpected command: ' + cmd);
        }
      }};
    });
    await p.goto('http://127.0.0.1:1443/manager.html');
    await p.getByRole('heading', { name: '电脑体检' }).waitFor();
    await p.getByRole('navigation', { name: '管理中心导航' }).getByRole('button', { name: '防护与更新', exact: true }).click();
    const panel = p.getByRole('region', { name: 'Windows 防护长期开关' });
    await panel.getByText('未关闭本功能').waitFor();
    const disable = panel.getByRole('button', { name: '长期关闭 Windows 防护', exact: true });
    assert.equal(await disable.isEnabled(), true);
    assert.equal(await panel.getByRole('button', { name: '恢复 Windows 防护', exact: true }).count(), 0);
    assert.match(await panel.innerText(), /篡改防护\s*关闭/);
    assert.match(await panel.innerText(), /WinDefend 启动类型\s*自动/);

    // Cancelling the explicit confirmation performs no write.
    await disable.click();
    const disableDialog = p.getByRole('dialog', { name: '长期关闭 Windows 防护？' });
    await disableDialog.getByText('DisableRealtimeMonitoring', { exact: false }).waitFor();
    await disableDialog.getByRole('button', { name: '取消', exact: true }).click();
    assert.equal(await disableDialog.count(), 0);
    assert.equal(await p.evaluate(() => window.calls.filter(([name]) => name === 'manager_protection_switch_apply').length), 0);

    // Confirmed disable shows the readback receipt and switches the panel to managed.
    await disable.click();
    await disableDialog.getByRole('button', { name: '确认关闭并继续', exact: true }).click();
    const receipt = panel.getByRole('status', { name: '防护开关回执' });
    await receipt.getByText('配置已写入并回读：Defender 防病毒与实时保护均报告关闭。', { exact: false }).waitFor();
    await receipt.getByText(/WinDefend 服务仍在运行/).waitFor();
    await receipt.getByText(/可能被 Windows 保护机制忽略/).waitFor();
    assert.equal(await disable.isDisabled(), true);
    const restore = panel.getByRole('button', { name: '恢复 Windows 防护', exact: true });
    await restore.waitFor();
    assert.match(await panel.innerText(), /已长期关闭/);
    assert.match(await panel.innerText(), /原值备份/);
    assert.match(await panel.innerText(), /WinDefend 启动类型\s*禁用\s*原值\s*自动/);

    // Restore confirms, calls the typed restore action and refreshes both panels.
    await restore.click();
    const restoreDialog = p.getByRole('dialog', { name: '恢复 Windows 防护？' });
    await restoreDialog.getByRole('button', { name: '确认恢复', exact: true }).click();
    await receipt.getByText('原值已还原，Defender 防病毒与实时保护当前报告开启。').waitFor();
    await panel.getByText('未关闭本功能').waitFor();
    assert.equal(await restore.count(), 0);
    assert.equal(await disable.isEnabled(), true);
    assert.deepEqual(await p.evaluate(() => window.calls.filter(([name]) => name === 'manager_protection_switch_apply').map(([, args]) => args)),
      [{ action: 'disable' }, { action: 'restore' }]);
    await p.waitForFunction(() => window.calls.filter(([name]) => name === 'manager_protection').length >= 3);

    // Tamper Protection blocks the write and the UI says why.
    await p.evaluate(() => window.__setProtectionTamper(true));
    await panel.getByRole('button', { name: '刷新开关状态', exact: true }).click();
    await panel.getByText(/Windows 篡改防护正在开启/).waitFor();
    assert.equal(await disable.isDisabled(), true);
    assert.ok((await panel.innerText()).includes('篡改防护 开启'));
    await p.evaluate(() => window.__setProtectionTamper(false));
    await panel.getByRole('button', { name: '刷新开关状态', exact: true }).click();
    await panel.getByText(/Windows 篡改防护正在开启/).waitFor({ state: 'detached' });
    assert.equal(await disable.isEnabled(), true);
    assert.equal(errors.length, 0, errors.join('\n'));
    console.log('PASS protection switch: confirmation, disabled/restore receipt, backup pills, tamper-gated UI wiring');
  } finally {
    if (browser) await browser.close();
    await server.close();
  }
})().catch(e => { console.error(e); process.exitCode = 1; });
