const assert = require('node:assert/strict');
const path = require('node:path');
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
(async () => {
  const { createServer } = await import('vite');
  const dev = await createServer({ root: path.resolve(__dirname, '..'),
    optimizeDeps: { include: ['react', 'react-dom/client'] },
    server: { host: '127.0.0.1', port: 1446, strictPort: true, hmr: false } });
  let browser;
  try {
    await dev.listen();
    const html = await dev.transformIndexHtml('/taskmgr-fixture.html', `<!doctype html><html data-theme="mono"><div id="root"></div><script type="module">
import React from '/node_modules/.vite/deps/react.js';
import ReactDOM from '/node_modules/.vite/deps/react-dom_client.js';
import '/src/index.css';
import { TaskManagerGuard } from '/src/components/manager/TaskManagerGuard.tsx';
ReactDOM.createRoot(document.getElementById('root')).render(React.createElement('main',{className:'manager-main'},React.createElement(TaskManagerGuard)));
</script></html>`);
    browser = await chromium.launch({ headless: true, executablePath: process.env.CHROMIUM_PATH });
    const page = await browser.newPage({ viewport: { width: 900, height: 680 } });
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    await page.route('**/taskmgr-fixture.html', r => r.fulfill({ contentType: 'text/html', body: html }));
    await page.addInitScript(() => {
      let attempts = 0;
      const state = { enabled: false, elevated: false, checked_ms: null, detected: 0,
        verified: 0, hidden: 0, unverified: 0, error: null, events: [] };
      window.guardCalls = [];
      window.__TAURI_INTERNALS__ = { async invoke(command, args) {
        window.guardCalls.push([command, args]);
        if (command === 'get_taskmgr_guard_status') return structuredClone(state);
        if (command === 'set_taskmgr_guard_enabled') {
          if (attempts++ === 0) throw 'Fixture settings write failed';
          state.enabled = args.enabled; return structuredClone(state);
        }
        if (command === 'check_taskmgr_guard') {
          state.checked_ms = Date.now(); state.detected = 63; state.verified = 63; state.hidden = 62;
          state.events = [{ time_ms: Date.now(), detected: 63, closed: [10,11,12,13,14,15,16,17], blocked: 0,
            available_before: 2 ** 30, available_after: 2 * 2 ** 30, detail: 'Fixture verified exits' }];
          return structuredClone(state);
        }
        throw new Error(command);
      }};
    });
    await page.goto('http://127.0.0.1:1446/taskmgr-fixture.html');
    const region = page.getByRole('region', { name: '任务管理器残留守护' });
    const enable = () => region.getByRole('button', { name: '开启自动处理', exact: true });
    await enable().waitFor();
    await page.waitForFunction(() => !document.querySelector('button').disabled);
    assert.equal(await page.evaluate(() => window.guardCalls.some(([name]) => name !== 'get_taskmgr_guard_status')), false);
    await enable().click();
    await region.getByRole('alert').getByText('Fixture settings write failed').waitFor();
    assert.equal(await enable().getAttribute('aria-pressed'), 'false');
    await enable().click();
    const disable = region.getByRole('button', { name: '关闭自动处理', exact: true });
    await disable.waitFor();
    assert.equal(await disable.getAttribute('aria-pressed'), 'true');
    await region.getByText(/权限不足的管理员实例会跳过/).waitFor();
    await region.getByRole('button', { name: '检查残留', exact: true }).click();
    await region.getByText(/发现 63 个/).waitFor();
    await region.locator('summary').click();
    await region.getByText(/已确认结束 8 个/).waitFor();
    await region.getByText(/系统可用内存实测/).waitFor();
    await disable.click();
    await enable().waitFor();
    assert.deepEqual(await page.evaluate(() => window.guardCalls.filter(([name]) => name === 'set_taskmgr_guard_enabled').map(([,args]) => args)),
      [{ enabled: true }, { enabled: true }, { enabled: false }]);
    await page.setViewportSize({ width: 728, height: 700 });
    assert.equal(await region.evaluate(e => e.scrollWidth <= e.clientWidth + 1), true);
    assert.deepEqual(errors, []);
    console.log('Task Manager guard UI: settings failures, scoped IPC, history, and narrow layout passed.');
  } finally { if (browser) await browser.close(); await dev.close(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
