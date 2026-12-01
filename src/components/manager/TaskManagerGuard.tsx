import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { ShieldCheck } from 'lucide-react';
import { bytes } from '../monitor/ResourceChart';

type GuardEvent = {
  time_ms: number; detected: number; closed: number[]; blocked: number;
  available_before: number | null; available_after: number | null; detail: string;
};
type GuardStatus = {
  enabled: boolean; elevated: boolean; checked_ms: number | null; detected: number;
  verified: number; hidden: number; unverified: number; error: string | null; events: GuardEvent[];
};
const message = (error: unknown) => error instanceof Error ? error.message : String(error);

export function TaskManagerGuard() {
  const [status, setStatus] = useState<GuardStatus>();
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let active = true, pending = false;
    const refresh = async () => {
      if (pending || document.hidden) return;
      pending = true;
      try {
        const result = await invoke<GuardStatus>('get_taskmgr_guard_status');
        if (active) { setStatus(result); setError(''); }
      } catch (e) { if (active) setError(message(e)); }
      finally { pending = false; }
    };
    void refresh();
    const timer = window.setInterval(() => void refresh(), 5000);
    return () => { active = false; window.clearInterval(timer); };
  }, []);
  const run = async (command: string, args?: Record<string, unknown>) => {
    setBusy(true); setError('');
    try { setStatus(await invoke<GuardStatus>(command, args)); }
    catch (e) { setError(message(e)); }
    finally { setBusy(false); }
  };
  return <section className="resource-panel" aria-label="任务管理器残留守护">
    <div className="resource-line">
      <h3><ShieldCheck size={18} /> 任务管理器残留守护</h3>
      <div className="resource-actions">
        <button type="button" className={'toggle-btn' + (status?.enabled ? ' active-emerald' : '')}
          aria-pressed={status?.enabled ?? false} disabled={busy || !status}
          onClick={() => void run('set_taskmgr_guard_enabled', { enabled: !status?.enabled })}>
          {status?.enabled ? '关闭自动处理' : '开启自动处理'}</button>
        <button type="button" className="toggle-btn" disabled={busy || !status}
          onClick={() => void run('check_taskmgr_guard')}>{busy ? '正在检查…' : '检查残留'}</button>
      </div>
    </div>
    <p>自动处理持续残留的后台重复任务管理器，保留正在显示的窗口和至少一个实例。其他应用与工作任务不在自动结束范围。</p>
    <p>{status?.enabled ? '后台守护已开启，管理中心收起后仍会检查。' : '自动处理已关闭，检查按钮只读取当前状态。'}
      {' '}新启动的实例保留两分钟，并经过连续检查才会处理。</p>
    {status && <p>上次检查：{status.checked_ms ? new Date(status.checked_ms).toLocaleTimeString() : '等待检查'}
      {' · '}发现 {status.detected} 个，已核实 {status.verified} 个，其中后台无窗口 {status.hidden} 个。</p>}
    {status && !status.elevated && <p>当前为普通权限；权限不足的管理员实例会跳过并记录。需要时可手动打开管理员硬件会话。</p>}
    {!!status?.unverified && <p>有 {status.unverified} 个实例的路径或权限未能核实，已保留。</p>}
    {(error || status?.error) && <p role="alert">{error || status?.error}</p>}
    {!!status?.events.length && <details>
      <summary>最近处理记录（{status.events.length}）</summary>
      <ul>{status.events.slice(0, 8).map((event, index) => <li key={event.time_ms + ':' + index}>
        {new Date(event.time_ms).toLocaleString()} · 已确认结束 {event.closed.length} 个，跳过 {event.blocked} 个。
        {' '}{event.detail}
        {event.available_before != null && event.available_after != null && <small>
          {' '}系统可用内存实测：{bytes(event.available_before)} → {bytes(event.available_after)}；读数也会受其他应用影响。
        </small>}
      </li>)}</ul>
    </details>}
  </section>;
}
