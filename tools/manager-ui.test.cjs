// Real React entry point with deterministic Tauri IPC responses.
const assert = require('node:assert/strict');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');

(async () => {
  const root = path.resolve(__dirname, '..');
  const { createServer, preview } = await import(pathToFileURL(path.join(root, 'node_modules/vite/dist/node/index.js')));
  const production = process.env.OPENREVO_TEST_DIST === '1';
  const server = production ? await preview({ root, preview: { host: '127.0.0.1', port: 1442, strictPort: true } }) : await createServer({ root, server: { host: '127.0.0.1', port: 1442, strictPort: true, hmr: false } });
  let browser;
  try {
    if (!production) await server.listen();
    browser = await chromium.launch({ headless: true, executablePath: process.env.CHROMIUM_PATH });
    const p = await browser.newPage({ viewport: { width: 1050, height: 760 } });
    const errors = [];
    p.on('pageerror', e => errors.push(e.message));
    await p.addInitScript(() => {
      const time = Date.now(), receipts = [];
      const drive = { root: 'D:\\', total: 128 * 2 ** 30, free: 40 * 2 ** 30 };
      const row = { id: 17, path: 'D:\\scratch\\Fixture.tmp', category: 'fixture', logical: 2048000,
        allocated: 2097152, count: 1, group: null };
      const gib = 2 ** 30;
      const current = { captured_ms: time, totals: { total: 128 * gib, free: 36 * gib, used: 88 * gib, reserved: 4 * gib, pool_unavailable: 0 },
        classified: [35, 20, 15, 2, 6].map(n => n * gib), unresolved: 10 * gib,
        recycle: { bytes: 1111, items: 7 }, skipped: 1, unknown_allocation: 1 };
      const previous = { ...current, captured_ms: time - 3600000,
        totals: { ...current.totals, free: 46 * gib, used: 82 * gib }, unresolved: 4 * gib };
      let target, saved = false, awake = false;
      let volumeLevel = 39, muted = false, power = 'balanced';
      const quick = () => ({ audio: { value: { device: 'fixture-speaker', volume: volumeLevel, muted }, problem: null },
        power: { value: power, problem: null } });
      let disabled = false, polls = 0, cancel = false, pending;
      let uninstallJob = null, uninstallChecks = 0;
      const desktopKey = 'desktop:' + 'a'.repeat(64);
      const standby = { reason_code: 1, entered: true, disconnected: true, on_ac: false,
        sleep_us: 266729578, screen_off_us: 290145, scenario: 104, boot: 12 };
      window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
      window.calls = [];
      const hardware = { mode: 2, timer: 600, fans: [0, 2510], charge: [1, 80, 100], warnings: [] };
      const status = (kind, state) => ({ id: kind === 'cleanup' ? 45 : 43, kind, state,
        scope: kind === 'cleanup' ? '当前用户' : 'D:\\scratch', volume: drive, total: [1, 1, 2, 1], notes: [],
        duplicates_requested: !!target?.verify_duplicates,
        cleanup_summary: kind === 'cleanup' && state === 'complete' ? { candidates: 1, allocated: 2097152, unknown: 0 } : null,
        overview: target?.kind === 'volume' && state === 'partial' ?
          { current, previous, save_available: true, saved, notice: null } : null,
        progress: { files: 82, skipped: 1, logical: 2048000, allocated: 2097152 },
        stats: { logical: 2048000, allocated: 2097152, aliases: 2, unknown_allocation: 1 },
      });
      window.__TAURI_INTERNALS__ = { transformCallback: () => 1, metadata: {currentWindow:{label:'main'},currentWebview:{label:'main'}}, invoke: async (cmd, args) => {
        if (location.pathname === '/' && !cmd.startsWith('manager_') && cmd !== 'open_pc_manager') {
          if (cmd === 'get_custom_plugins') return [];
          if (cmd === 'get_app_config') return {};
          return null;
        }
        window.calls.push([cmd, args]);
        switch (cmd) {
          case 'manager_session': return { hardware: false,
            recovery: location.search === '?recovery=1' ? '现有 OpenRevo 会话（PID 1234）未能打开窗口。' : null };
          case 'manager_hardware_service': {
            const a = args.action;
            if (a.op === 'mode') hardware.mode = a.value;
            if (a.op === 'timer') hardware.timer = a.seconds;
            if (a.op === 'charge') throw '硬件状态已变化，请刷新后重试';
            return { ...hardware };
          }
          case 'manager_hardware_panel': throw '已取消 Windows 管理员确认，管理中心保持打开。';
          case 'manager_quick_controls': return quick();
          case 'manager_set_quick_control': {
            const action = args.action;
            if (action.kind === 'volume') volumeLevel = action.level - 1; // Driver readback can differ.
            if (action.kind === 'mute') muted = action.muted;
            if (action.kind === 'energy') power = action.mode;
            return quick();
          }
          case 'get_background_awake_status': return { enabled: awake, remaining_ms: awake ? 30 * 60000 : null,
            duration_minutes: awake ? 30 : null, end_reason: null, power_source: 'ac', modern_standby: true, limited_on_battery: false };
          case 'set_background_awake': awake = args.enable; return awake;
          case 'get_screen_off_mode': return 'blank';
          case 'turn_off_screen': return;
          case 'manager_hardware_overview': return { cpu_name: 'Fixture Processor', cpu_percent: 43, gpu_3d_percent: null,
            memory: { total_mb: 32768, free_mb: 8192, percent_load: 75 }, battery_percent: 0, on_ac: false };
          case 'manager_health': return { time_ms: time, memory: { visible: 32 * 2 ** 30, available: 7 * 2 ** 30, load: 78 },
            antivirus: 'good', firewall: 'unavailable', volumes: [drive] };
          case 'manager_inventory':
            if (args.kind === 'health') return { updates: [{ time_ms: time, title: 'Fixture Update', result: 2 }], warnings: [] };
            if (args.kind === 'events') return { rows: [
              { time_ms: time, kind: 'display', source: 'Display', event_id: 4101, record: 314, detail: 'Fixture driver' },
              { time_ms: time, kind: 'standby_exit', source: 'Kernel-Power', event_id: 507, record: 316, detail: 'Fixture wake', standby },
              { time_ms: time - 267000, kind: 'standby_enter', source: 'Kernel-Power', event_id: 506, record: 315, detail: 'SC_MONITORPOWER',
                standby: { ...standby, entered: null, disconnected: null, sleep_us: null, screen_off_us: null } },
            ], warnings: [] };
            if (args.kind === 'startup') return { rows: [{ name: 'Fixture Service', source: 'service', detail: 'FixtureSvc', state: 'Running' }], warnings: [] };
            return { rows: [
              { name: 'Another Fixture', publisher: 'Example', version: '2', kind: 'desktop', scope: 'machine32' },
              ...(uninstallChecks > 1 ? [] : [{ entry_id: 'exm', name: 'Fixture Game', publisher: 'Example', version: '1.8',
                kind: 'desktop', scope: 'user', estimated_bytes: 3 * gib, removal_key: desktopKey }]),
            ], warnings: [] };
          case 'manager_connection': return { captured_ms: time, routes_read: true, route_total: 1, profiles_read: true, dns_read: true,
            routes: [{ family: 4, index: 3, interface: 'Fixture Ethernet', prefix: '0.0.0.0/0',
              next_hop: '192.0.2.1', route_metric: 5, interface_metric: 15, total_metric: 20 }],
            profiles: [{ index: 3, interface: 'Fixture Ethernet', ipv4: 'Internet', ipv6: 'NoTraffic' }],
            dns: [{ index: 3, family: 4, interface: 'Fixture Ethernet', servers: ['192.0.2.53'] }],
            split_default: [], proxy_manual: false, proxy_pac: true, warnings: [] };
          case 'manager_maintenance_status': return args.lane === 'apps' ? uninstallJob : null;
          case 'manager_maintenance_start': {
            const action = args.action;
            if (action.kind !== 'uninstall' || action.key !== desktopKey || action.name !== 'Fixture Game') throw new Error('Wrong uninstall target');
            return uninstallJob = { id: 78, state: 'complete', started_ms: time, finished_ms: time,
              result: { name: action.name, removed: false, reboot_required: false, code: null, desktop_handoff: true, readback: 'submitted' },
              error: null };
          }
          case 'manager_uninstall_readback': {
            if (!uninstallJob || args.id !== uninstallJob.id) throw new Error('Wrong readback job');
            const removed = ++uninstallChecks === 2;
            uninstallJob = { ...uninstallJob, result: { ...uninstallJob.result, removed, readback: removed ? 'removed' : 'changed' } };
            return uninstallJob;
          }
          case 'manager_startup': return { rows: [{ name: 'Fixture Startup', id: 'id', source: 'user-run', detail: 'Demo',
            state: disabled ? 'backup' : 'registered', action: disabled ? 'restore' : 'disable' }], warnings: [] };
          case 'manager_peaks': return [{ time_ms: time - 1, metric: 'cpu', value: 53 }];
          case 'get_resource_history': return [];
          case 'manager_scan': target = args.target; saved = false; polls = 0; cancel = false; return status(args.target.kind === 'cleanup' ? 'cleanup' : 'space', 'running');
          case 'manager_save_volume_snapshot': saved = true; return status('space', 'partial');
          case 'manager_scan_cancel': cancel = true; return;
          case 'manager_scan_status': return args.id === 45 ? status('cleanup', cancel ? 'canceled' : 'complete') : status('space', cancel ? 'canceled' : ++polls >= 2 ? 'partial' : 'running');
          case 'manager_scan_page': return args.section === 'duplicates' ?
            [{ ...row, group: 1 }, { ...row, id: 18, path: 'D:\\scratch\\Duplicate.tmp', group: 1 }] : [row];
          case 'manager_preview':
            pending = args.action;
            return { id: 77, kind: pending.kind,
              caption: pending.kind === 'cleanup' ? '移入 Windows 回收站' : pending.kind === 'close' ? '请求应用正常关闭' : '启动项预览',
              items: [pending.kind === 'startup' ? 'Fixture Startup' : 'Fixture.tmp'], selected_bytes: null, recovery: 'Fixture recovery path' };
          case 'manager_apply': {
            if (pending.kind === 'startup') disabled = !pending.restore;
            const r = { id: receipts.length, time_ms: time, kind: pending.kind, canceled: false,
              rows: [{ item: 'Fixture', status: 'done', detail: 'Fixture readback' }], volumes: [] };
            receipts.push(r); return r;
          }
          case 'manager_receipts': return receipts;
          case 'manager_shell':
          case 'manager_reveal':
          case 'release_resource_view': return;
          case 'get_resource_snapshot':
            return { history: { enabled: false, error: null }, recent: [], mode: 'foreground',
              snapshot: { time_ms: time, summary: Array(10).fill(null), memory: {}, processes: [
                { key: 'proc:10:123', pid: 10, name: 'Fixture.exe', group: 'same-bin', private_resident: 1024, private_commit: 2048, cpu_percent: 14 },
                { key: 'proc:12:456', pid: 12, name: 'Fixture.exe', group: 'same-bin', private_resident: null, private_commit: 2048, cpu_percent: null },
              ], disks: [], interfaces: [], process_source: 'Windows fixture', logical_cpus: 8, sampled_in_ms: 0 } };
          default: throw new Error('Unexpected command: ' + cmd);
        }
      }};
    });
    await p.goto('http://127.0.0.1:1442/manager.html?recovery=1');
    await p.getByRole('heading', { name: '恢复中心' }).waitFor();
    await p.getByText('现有 OpenRevo 会话（PID 1234）未能打开窗口。', { exact: true }).waitFor();
    await p.getByText('内存使用率 78% · 可用 7.0 GiB / 32.0 GiB').waitFor();
    await p.getByRole('button', { name: '刷新读数' }).click();
    await p.waitForFunction(() => window.calls.filter(([name]) => name === 'manager_health').length === 2);
    assert.deepEqual(new Set(await p.evaluate(() => window.calls.map(([name]) => name))),
      new Set(['manager_session', 'manager_health']));
    assert.equal(await p.getByRole('button', { name: '打开完整硬件调校' }).count(), 0);
    await p.goto('http://127.0.0.1:1442/?preview=bld');
    await p.locator('.nav-tab').filter({hasText:'管理中心'}).click();
    await p.locator('.shell-viewport .manager-inline').waitFor();
    assert.equal(p.context().pages().length, 1);
    assert.equal(await p.evaluate(() => window.calls.some(([c]) => c === 'open_pc_manager')), false);
    await p.locator('.nav-tab').filter({hasText:'状态总览'}).click();
    assert.equal(await p.locator('.manager-inline').count(), 0);
    await p.goto('http://127.0.0.1:1442/manager.html');
    await p.getByText('Fixture Update').waitFor();
    assert.equal(await p.evaluate(() => window.calls.some(([c]) => c === 'manager_scan')), false);
    const b = (name, parent = p) => parent.getByRole('button', { name, exact: typeof name === 'string' });
    const tab = name => b(name, p.getByRole('navigation', { name: '管理中心导航' })).click();
    assert.equal(await p.locator('.manager-pulse button').count(), 3);
    await tab('快捷控制');
    const hw = p.getByRole('region', { name: '日常硬件控制' });
    await hw.getByText(/风扇 1：0 RPM/).waitFor();
    await hw.getByRole('button', { name: '性能' }).click();
    await hw.getByRole('button', { name: '性能', pressed: true }).waitFor();
    await hw.getByLabel('背光延时').selectOption('0');
    await hw.getByRole('button', { name: '应用延时' }).click();
    await hw.getByLabel('充电上限').selectOption('100');
    await hw.getByRole('button', { name: '应用充电上限' }).click();
    await hw.getByText(/硬件状态已变化/).waitFor();
    assert.equal(await hw.getByLabel('充电上限').count(), 0);
    await hw.getByRole('button', { name: '刷新硬件读数' }).click();
    await hw.getByText(/当前：80%/).waitFor();
    assert.deepEqual(await p.evaluate(() => window.calls.filter(([c]) => c === 'manager_hardware_service').map(([, a]) => a.action)),
      [{ op: 'status' }, { op: 'mode', expected: 2, value: 3 }, { op: 'timer', expected: 600, seconds: 0 },
        { op: 'charge', enabled: 1, first: 80, second: 100, limit: 100 }, { op: 'status' }]);
    assert.equal(await p.evaluate(() => window.calls.some(([name]) => name === 'manager_hardware_panel')), false);
    assert.equal(await b('打开完整硬件调校').count(), 0);
    const controls = p.getByRole('region', { name: '本机快捷控制' });
    await controls.getByRole('slider', { name: '输出音量' }).fill('51');
    await b('应用音量', controls).click();
    await controls.getByText(/Windows 回读音量：50%/).waitFor();
    await b('静音', controls).click();
    await b('取消静音', controls).waitFor();
    await controls.getByLabel('Windows 能源模式').selectOption('efficiency');
    await b('应用能源模式', controls).click();
    await controls.getByText(/Windows 回读能源模式：最佳能效/).waitFor();
    assert.deepEqual(await p.evaluate(() => window.calls.filter(([c]) => c === 'manager_set_quick_control').map(([,args]) => args.action)),
      [{ kind: 'volume', device: 'fixture-speaker', expected: 39, level: 51 },
        { kind: 'mute', device: 'fixture-speaker', expected: false, muted: true },
        { kind: 'energy', expected: 'balanced', mode: 'efficiency' }]);
    assert.equal(await p.evaluate(() => window.calls.some(([c]) => c === 'manager_shell')), false);
    await b('开启保活').click();
    await b('停止保活').waitFor();
    assert.deepEqual(await p.evaluate(() => window.calls.find(([c]) => c === 'set_background_awake')[1]), { enable: true, minutes: 30 });
    await b('黑屏').click();
    await p.waitForFunction(() => window.calls.some(([c]) => c === 'turn_off_screen'));
    await b('停止保活').waitFor(); // Black screen does not stop the task lease.
    await b('停止保活').click();
    await b('开启保活').waitFor();
    await tab('电脑体检');
    await b('开始全面体检').click();
    await p.getByText(/1 个可回收候选 · 已知占盘/).waitFor();
    assert.equal(await p.evaluate(() => window.calls.filter(([c]) => c === 'manager_apply').length), 0);
    await b('预览首批回收（最多 40 项）').click();
    const quickCleanup = p.getByRole('dialog', { name: '移入 Windows 回收站' });
    await quickCleanup.getByText('Fixture.tmp', { exact: true }).waitFor();
    assert.deepEqual(await p.evaluate(() => window.calls.findLast(([c]) => c === 'manager_preview')[1].action),
      { kind: 'cleanup', job_id: 45, ids: [17] });
    await b('取消', quickCleanup).click();
    await tab('资源去向');
    await p.getByText(/≥ 1(?:\.0)? KiB/).waitFor();
    await b(/Fixture.exe（2 个进程）/).click();
    await b('预览关闭 Fixture.exe 10').click();
    const close = p.getByRole('dialog', { name: '请求应用正常关闭' });
    await b('取消', close).click();
    assert.equal(await p.evaluate(() => window.calls.filter(([c]) => c === 'manager_apply').length), 0);
    await tab('存储与清理');
    await b('选择目录并扫描').click();
    assert.equal(await b('打开完整硬件调校').count(), 0);
    await b('取消扫描').click();
    await p.getByText(/已取消；以下不作为完整统计/).waitFor();
    await b('扫描选中卷').click();
    const volume = p.getByRole('region', { name: '整盘空间对账' });
    await volume.getByRole('img', { name: '整盘已用空间分类图' }).waitFor();
    await volume.getByText(/系统已用变化/).waitFor();
    assert.match(await volume.locator('.manager-data-pills').innerText(), /\+6(?:\.0+)? GiB/);
    assert.match(await volume.getByText(/卷容量余差\s*\+4/).innerText(), /GiB/);
    assert.match(await volume.getByText(/系统报告的保留空间/).innerText(), /4(?:\.0+)? GiB/);
    assert.equal(await p.evaluate(() => window.calls.filter(([c]) => c === 'manager_save_volume_snapshot').length), 0);
    assert.equal(await p.evaluate(() => window.calls.filter(([c]) => c === 'manager_scan').at(-1)[1].target.verify_duplicates), false);
    await b('保存本次卷快照', volume).click();
    await b('本次快照已保存', volume).waitFor();
    assert.equal(await p.evaluate(() => window.calls.filter(([c]) => c === 'manager_save_volume_snapshot').length), 1);
    await p.getByRole('checkbox', { name: '同时校验重复文件内容' }).check();
    await b('选择目录并扫描').click();
    assert.equal(await p.evaluate(() => window.calls.filter(([c]) => c === 'manager_scan').at(-1)[1].target.verify_duplicates), true);
    await p.getByRole('img', { name: '文件夹占盘比例图' }).waitFor();
    await b('重复文件').click();
    await p.getByText('Duplicate.tmp', { exact: false }).first().waitFor();
    await b('扫描可回收项目').click();
    await p.getByRole('checkbox', { name: '选择 Fixture.tmp' }).check();
    await b('预览回收').click();
    await p.getByRole('dialog', { name: '移入 Windows 回收站' }).waitFor();
    await b('确认并执行').click();
    await p.getByText('Fixture readback', { exact: true }).waitFor();
    await tab('启动项');
    await b('预览禁用').click();
    await b('确认并执行').click();
    await b('预览恢复').click();
    await b('确认并执行').click();
    await b('预览禁用').waitFor();
    await p.getByLabel('启动项范围').selectOption('system');
    await p.getByText('Fixture Service', { exact: false }).waitFor();
    assert.equal(await b('预览禁用').count(), 0);
    await tab('软件管理');
    await p.getByText('Fixture Game').waitFor();
    await p.getByRole('searchbox', { name: '搜索软件' }).fill('not-found');
    await p.getByText('没有匹配的可见条目。').waitFor();
    await p.getByRole('searchbox', { name: '搜索软件' }).fill('');
    await p.getByRole('checkbox', { name: '仅显示可直接卸载' }).check();
    assert.equal(await p.getByText('Another Fixture').count(), 0);
    await b('卸载 Fixture Game').click();
    await p.getByText(/原安装登记仍在/).waitFor();
    assert.equal(await p.evaluate(() => window.calls.filter(([c]) => c === 'manager_shell').length), 0);
    await b('核对卸载结果').click();
    await p.getByText(/安装登记已变化，不能确认卸载/).waitFor();
    await b('核对卸载结果').click();
    await p.getByText(/对应安装登记已移除/).waitFor();
    await p.getByText('没有匹配的可见条目。').waitFor();
    await b('打开 Windows 卸载界面').click();
    await tab('网络诊断');
    assert.equal(await p.evaluate(() => window.calls.filter(([c]) => c === 'manager_connection').length), 0);
    await b('读取本机网络').click();
    await p.getByText('192.0.2.1', { exact: true }).waitFor();
    await p.getByText(/192\.0\.2\.53/).waitFor();
    await b('检查待机断连记录').click();
    assert.equal(await p.getByLabel('事件类别').inputValue(), 'standby');
    await b(/退出现代待机/).click();
    await p.getByText(/266\.7 秒/).waitFor();
    await p.getByText(/同一启动周期和待机场景/).waitFor();
    await p.getByLabel('事件类别').selectOption('all');
    await b(/显示驱动重置/).click();
    await p.getByText('事件前后两分钟的实测分钟峰值').waitFor();
    await tab('操作记录');
    await p.locator('.manager-receipt').first().waitFor();
    assert.equal(await p.locator('.manager-receipt').count(), 3);
    await p.setViewportSize({ width: 430, height: 640 });
    assert.equal(await p.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1), true);
    assert.deepEqual(errors, []);
    console.log('PASS management center: health scan and preview, permissions, awake, storage, startup, exact desktop uninstall/readback, network and standby evidence, narrow layout');
  } finally {
    if (browser) await browser.close();
    if (production) server.httpServer.close(); else await server.close();
  }
})().catch(e => { console.error(e); process.exitCode = 1; });
