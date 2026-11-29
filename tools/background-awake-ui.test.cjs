const assert = require('node:assert/strict');
const path = require('node:path');
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');

(async () => {
  const { createServer } = await import('vite');
  const dev = await createServer({ root: path.resolve(__dirname, '..'),
    optimizeDeps: { include: ['react', 'react-dom/client'] },
    server: { host: '127.0.0.1', port: 1443, strictPort: true, hmr: false } });
  let browser;
  try {
    await dev.listen();
    const html = await dev.transformIndexHtml('/awake-fixture.html', `<!doctype html><div id="root"></div><script type="module">
import React from '/node_modules/.vite/deps/react.js';
import ReactDOM from '/node_modules/.vite/deps/react-dom_client.js';
import { BackgroundAwakeSwitch } from '/src/components/overview/BackgroundAwakeSwitch.tsx';
ReactDOM.createRoot(document.getElementById('root')).render(React.createElement(BackgroundAwakeSwitch));</script>`);
    browser = await chromium.launch({ headless: true, executablePath: process.env.CHROMIUM_PATH });
    const page = await browser.newPage();
    await page.route('**/awake-fixture.html', route => route.fulfill({ contentType: 'text/html', body: html }));
    await page.addInitScript(() => {
      const callbacks = new Map();
      let listener, next = 0, active = false, attempts = 0, remaining = null, duration = null, ended = null, battery = false;
      let batterySession = false, batteryConfirmed = false, restoreError = null;
      const status = () => ({ enabled: active, remaining_ms: remaining, duration_minutes: duration, end_reason: ended,
        power_source: battery ? 'battery' : 'ac', modern_standby: true, limited_on_battery: battery && !batteryConfirmed,
        battery_available: true, battery_session: batterySession, battery_confirmed: batteryConfirmed,
        battery_restore_error: restoreError });
      window.__TAURI_INTERNALS__ = {
        transformCallback(callback) { callbacks.set(++next, callback); return next; },
        unregisterCallback(id) { callbacks.delete(id); },
        async invoke(name, args) {
          if (name === 'plugin:event|listen') { listener = args.handler; return 1; }
          if (name === 'plugin:event|unlisten') return;
          if (name === 'get_background_awake_status') return status();
          if (name !== 'set_background_awake') throw new Error(name);
          if (attempts++ === 0) throw 'Windows 请求失败';
          await new Promise(resolve => { window.finishRequest = resolve; });
          active = args.enable;
          remaining = args.enable && args.minutes ? args.minutes * 60000 : null;
          duration = args.enable ? args.minutes : null;
          ended = args.enable ? null : 'manual';
          batterySession = batteryConfirmed = args.enable && args.batterySession === true;
          window.appliedBatterySession = args.batterySession;
          if (!args.enable) restoreError = null;
          window.appliedMinutes = args.minutes;
          return active;
        },
      };
      window.emitFromTray = (value, reason = null, dc = false) => {
        active = value; remaining = null; duration = null; ended = reason; battery = dc;
        callbacks.get(listener)({ payload: status() });
      };
      window.changeBatteryReadback = (confirmed, recoveryError = null) => {
        batteryConfirmed = confirmed; restoreError = recoveryError;
        if (restoreError) { active = false; batterySession = false; }
        callbacks.get(listener)({ payload: status() });
      };
    });
    await page.goto('http://127.0.0.1:1443/awake-fixture.html');
    const button = page.getByRole('button', { name: '后台任务保活', exact: true });
    await page.waitForFunction(() => document.querySelector('button')?.getAttribute('aria-pressed') === 'false');
    await button.click();
    assert.equal(await page.getByRole('alert').textContent(), 'Windows 请求失败');
    assert.equal(await button.getAttribute('aria-pressed'), 'false');
    const duration = page.getByRole('combobox', { name: '后台任务保活时长' });
    await duration.selectOption('120');
    await button.click();
    await page.waitForFunction(() => typeof window.finishRequest === 'function');
    assert.equal(await button.isDisabled(), true);
    assert.equal(await button.getAttribute('aria-pressed'), 'false');
    await page.evaluate(() => window.finishRequest());
    await page.waitForFunction(() => document.querySelector('button')?.getAttribute('aria-pressed') === 'true');
    assert.equal(await page.evaluate(() => window.appliedMinutes), 120);
    assert.match(await button.textContent(), /02:00:00|01:59:\d\d/);
    assert.equal(await duration.isDisabled(), false);
    await duration.selectOption('custom');
    const custom = page.getByRole('spinbutton', { name: '自定义保活分钟数' });
    const renew = page.getByRole('button', { name: '从现在重新计时' });
    await custom.fill('1441');
    assert.equal(await renew.isDisabled(), true);
    await custom.fill('7');
    await page.evaluate(() => { window.finishRequest = undefined; });
    await renew.click();
    await page.waitForFunction(() => typeof window.finishRequest === 'function');
    assert.equal(await button.getAttribute('aria-pressed'), 'true');
    await page.evaluate(() => window.finishRequest());
    await page.waitForFunction(() => window.appliedMinutes === 7);
    await page.getByText(/00:07:00|00:06:\d\d/).waitFor();
    await page.evaluate(() => window.emitFromTray(false, 'system_sleep', true));
    await page.waitForFunction(() => document.querySelector('button')?.getAttribute('aria-pressed') === 'false');
    await page.getByText(/系统进入过睡眠，已停止/).waitFor();
    await page.getByText(/Windows 仍可能在 5 分钟后撤销请求/).waitFor();
    assert.equal(await duration.isDisabled(), false);
    await duration.selectOption('0');
    const battery = page.getByRole('checkbox', { name: '限时电池任务' });
    await battery.check();
    assert.equal(await duration.inputValue(), '30');
    assert.equal(await duration.locator('option[value="0"]').evaluate(option => option.disabled), true);
    await page.evaluate(() => { window.finishRequest = undefined; });
    await button.click();
    await page.waitForFunction(() => typeof window.finishRequest === 'function');
    await page.evaluate(() => window.finishRequest());
    await page.getByText(/已从 Windows 读回/).waitFor();
    assert.equal(await page.evaluate(() => window.appliedBatterySession), true);
    assert.equal(await duration.isDisabled(), true);
    assert.equal(await renew.count(), 0);
    await page.evaluate(() => window.changeBatteryReadback(false));
    await page.getByText(/电池保活效果未确认/).waitFor();
    await page.evaluate(() => window.changeBatteryReadback(false, '测试恢复失败'));
    await page.getByText(/电池睡眠设置恢复待处理/).waitFor();
    await page.evaluate(() => { window.finishRequest = undefined; });
    await page.getByRole('button', { name: '重试恢复' }).click();
    await page.waitForFunction(() => typeof window.finishRequest === 'function');
    await page.evaluate(() => window.finishRequest());
    await page.getByRole('button', { name: '重试恢复' }).waitFor({ state: 'hidden' });
    console.log('PASS background awake: confirmed start, error, explicit renewal, S0 sleep sync, finite battery opt-in, policy drift and recovery retry');
  } finally {
    if (browser) await browser.close();
    await dev.close();
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
