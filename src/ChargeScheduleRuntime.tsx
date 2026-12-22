import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import {
  DEFAULT_SCHEDULE, beginManualCharge, confirmManualCharge, nextChargeStart, parseSchedule, tickChargeSchedule,
} from './chargeSchedule.mjs';
import type { ChargeSchedule, ChargeSnapshot } from './chargeSchedule.mjs';

const KEY = 'openrevo.charge-schedule.v1';
const EVENT = 'openrevo-charge-schedule';
let busy = false;
let running = false;
let lastStatus = 'waiting';
const notify = () => window.dispatchEvent(new Event(EVENT));
const load = () => parseSchedule(window.localStorage.getItem(KEY));
const save = (state: ChargeSchedule) => window.localStorage.setItem(KEY, JSON.stringify(state));
const io = {
  now: () => new Date(),
  load,
  save,
  readPower: () => invoke<boolean | null>('get_native_charge_schedule_power'),
  readState: () => invoke<ChargeSnapshot & {matched?:boolean; available?:boolean}>('get_native_charge_state'),
  apply: (enabled:boolean, threshold:number, expected:ChargeSnapshot) =>
    invoke<{applied:boolean;state:ChargeSnapshot|null}>('apply_scheduled_native_charge', {enabled,threshold,expected}),
};
const sample = async () => {
  if (busy || !running) return;
  busy = true;
  notify();
  try { lastStatus = await tickChargeSchedule(new Date(), io); }
  catch { lastStatus = 'needs-review'; }
  finally { busy = false; notify(); }
};

export function useChargeScheduleRunner(active: boolean) {
  useEffect(() => {
    if (!active) return;
    running = true;
    const kick = () => { void sample(); };
    kick();
    const timer = window.setInterval(kick, 30_000);
    window.addEventListener('focus', kick);
    document.addEventListener('visibilitychange', kick);
    return () => {
      running = false;
      window.clearInterval(timer);
      window.removeEventListener('focus', kick);
      document.removeEventListener('visibilitychange', kick);
    };
  }, [active]);
}

/** Serialize manual overrides but retain the recovery receipt until verified. */
export function acquireManualCharge(expected: ChargeSnapshot): ((
  result: {applied:boolean;state:ChargeSnapshot|null}|undefined,
  requested:ChargeSnapshot,
) => boolean) | null {
  if (busy) return null;
  let before: ChargeSchedule;
  let journal: ChargeSchedule | null;
  try {
    before = load();
    journal = beginManualCharge(io, before);
  } catch {
    lastStatus = 'needs-review';
    notify();
    return null;
  }
  busy = true;
  notify();
  return (result, requested) => {
    try {
      if (!journal) return true;
      const current = load();
      const next = confirmManualCharge(current, before, journal, result, requested, expected);
      if (next !== current) save(next);
      lastStatus = !next.lease ? 'off' : next.lease.phase === 'owned' ? 'waiting' : 'needs-review';
      return next !== current;
    } catch {
      lastStatus = 'needs-review';
      return false;
    } finally {
      busy = false;
      notify();
    }
  };
}

const hints: Record<string, string> = {
  'off': '已关闭', 'waiting': '等待下一个充电时段',
  'waiting-ac': '未确认接通电源或安装版充电服务，未写入', 'unavailable': '未取得受支持的充电状态，未写入',
  'allowing-full': '已解除充电上限，正在允许满充；不代表已达到 100%',
  'already-full-enabled': '硬件已允许满充，计划未改动旧设置',
  'restored': '已回读确认恢复原上限', 'external-change': '检测到外部改动，未覆盖设置',
  'needs-review': '无法确认上次操作；请刷新并手动核对充电上限，计划不会自动重试',
  'changed': '设置已改变，本轮未操作',
};

export function ChargeScheduleControls() {
  const [data, setData] = useState<ChargeSchedule>({ ...DEFAULT_SCHEDULE });
  const [error, setError] = useState(false);
  const [status, setStatus] = useState(lastStatus);
  useEffect(() => {
    const render = () => {
      try { setData(load()); setError(false); }
      catch { setError(true); }
      setStatus(lastStatus);
    };
    render();
    window.addEventListener(EVENT, render);
    return () => window.removeEventListener(EVENT, render);
  }, []);
  const toggle = () => {
    if (busy) return;
    try {
      const current = load();
      if (current.lease && current.lease.phase !== 'owned') return;
      save({ ...current, enabled: !current.enabled });
      notify();
      void sample();
    } catch { setError(true); }
  };
  const review = data.lease !== null && data.lease.phase !== 'owned';
  const clearUncertain = () => {
    if (busy || !review) return;
    try {
      const current = load();
      if (!current.lease || current.lease.phase === 'owned') return;
      save({ ...current, enabled: false, lease: null });
      lastStatus = 'off';
      notify();
    } catch { setError(true); }
  };
  const next = nextChargeStart(new Date());
  return (
    <div className="quick-row" role="group" aria-label="定时满充">
      <div>
        <div className="sys-row-label">定时满充</div>
        <div className="sys-row-desc">周一至周四、周日 22:00 起允许满充，次日 06:00 后、接通电源时恢复原上限。以本机时间为准，需接通电源且 OpenRevo 正在运行；不会唤醒电脑，也不保证 22:00 已充满。</div>
        <div className="sys-row-desc" role="status">
          {error ? '无法读取定时设置，未执行计划' :
            (busy ? '正在处理…' : hints[status] ?? hints.waiting)}
          {review && <> · 原上限 {data.lease?.original.threshold1}%</>}
          {data.enabled && next && !review && <> · 下次 {next.toLocaleString()}</>}
        </div>
      </div>
      <div className="sys-row-controls">
        <button type="button" className={`toggle-btn${data.enabled ? ' active-indigo' : ''}`}
          role="switch" aria-checked={data.enabled} disabled={busy || error || review} onClick={toggle}>
          {data.enabled ? '关闭计划' : '开启计划'}
        </button>
        {review && <button type="button" className="toggle-btn" disabled={busy} onClick={clearUncertain}>停止计划（不修改当前上限）</button>}
      </div>
    </div>
  );
}
