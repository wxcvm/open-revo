import { useCallback, useEffect, useRef, useState } from 'react';
import { Sparkles } from 'lucide-react';
import { bytes } from '../monitor/ResourceChart';
import { dateTime, manager, textError } from './api';
import type { SmartAction, SmartStatus } from './api';

const resultText: Record<string, string> = {
  under_threshold: '未达到 1 GiB，未回收',
  deferred: '保活、扫描或其他维护期间跳过',
  finished: '已处理到达阈值的候选',
  interrupted: '会话停止或有其他任务，未继续',
  failed: '检查未完成',
};

export function SmartCleanup() {
  const [status, setStatus] = useState<SmartStatus>();
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const [minutes, setMinutes] = useState(120);
  const inFlight = useRef(false);
  const alive = useRef(false);
  const update = useCallback(async (action?: SmartAction) => {
    if (inFlight.current) return;
    inFlight.current = true;
    if (action) setBusy(true);
    try {
      const value = await manager.smart(action);
      if (alive.current) { setStatus(value); setError(''); }
    } catch (cause) {
      if (alive.current) setError(textError(cause));
    } finally {
      inFlight.current = false;
      if (alive.current && action) setBusy(false);
    }
  }, []);
  useEffect(() => {
    alive.current = true;
    void update();
    const timer = window.setInterval(() => { if (!document.hidden) void update(); }, 8000);
    return () => { alive.current = false; window.clearInterval(timer); };
  }, [update]);
  const last = status?.last;
  return <section className="resource-panel">
    <div className="resource-line"><h3><Sparkles size={18} /> 限时智能整理</h3><b>{status?.active ? '本次已开启' : status ? '未开启' : '等待状态'}</b></div>
    <p>只检查当前用户超过七天的 .tmp／.temp 文件。已知占盘累计达到 1 GiB 才移入回收站；不自动清进程内存、应用日志或回收站。</p>
    <div className="resource-actions">
      <label>启用时长 <select value={minutes} disabled={busy || status?.active} onChange={e => setMinutes(Number(e.target.value))}>
        <option value={30}>30 分钟</option><option value={120}>2 小时</option><option value={480}>8 小时</option>
      </select></label>
      <button type="button" className="toggle-btn active-indigo" disabled={busy || !status}
        onClick={() => void update(status?.active ? { kind: 'stop' } : { kind: 'start', minutes })}>
        {busy ? '等待 Windows 确认…' : status?.active ? '停止智能整理' : '开启本次智能整理'}</button>
      <small>手动开启后才运行；退出或到期停止。后台任务保活期间跳过。</small>
    </div>
    {status?.active && <p role="status">到期 {status.expires_ms && dateTime(status.expires_ms)}
      {status.next_ms && ' · 下次检查 ' + dateTime(status.next_ms)}</p>}
    {last && <p>上次：{dateTime(last.at_ms)} · {resultText[last.state] || last.state} · 已知候选 {bytes(last.observed)}
      {last.limited && '（达到读取上限）'} · 已回收 {last.moved} 项 · 未确认 {last.skipped} 项</p>}
    {(error || last?.detail) && <p className="manager-error" role="alert">{error || last?.detail}</p>}
  </section>;
}
