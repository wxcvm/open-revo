import React, { useCallback, useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';

interface MimoStatus {
  supported: boolean;
  enabled: boolean;
  power: 'ac' | 'battery' | 'unknown';
  registry_value: string | null;
  original_value: string | null;
  restore_pending: boolean;
  message: string;
}

type Action = { op: 'mimo_status' } | { op: 'mimo_opt_in'; expected: boolean; enabled: boolean } | { op: 'mimo_retry_restore' };
const MODE: Record<string, string> = { '0': 'Auto', '1': 'Static SMPS', '2': 'Dynamic SMPS', '3': 'No SMPS' };
const label = (value: string | null | undefined) => value == null ? '未知' : (MODE[value] ?? '未识别');

export const Ax210MimoPanel: React.FC = () => {
  const [state, setState] = useState<MimoStatus | null>(null);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const pending = useRef(false);
  const generation = useRef(0);

  const run = useCallback(async (action: Action) => {
    if (pending.current) return;
    pending.current = true;
    const id = ++generation.current;
    if (action.op !== 'mimo_status') setBusy(true);
    try {
      const s = await invoke<MimoStatus>('ax210_mimo_policy', { action });
      if (id !== generation.current) return;
      setState(s); setError('');
    } catch (e) {
      if (id === generation.current) setError(String(e));
    } finally {
      pending.current = false;
      setBusy(false);
    }
  }, []);

  useEffect(() => {
    void run({ op: 'mimo_status' });
    const timer = setInterval(() => void run({ op: 'mimo_status' }), 5000);
    return () => { ++generation.current; clearInterval(timer); };
  }, [run]);

  const toggle = () => {
    if (!state || busy || (!state.enabled && !state.supported)) return;
    void run({ op: 'mimo_opt_in', expected: state.enabled, enabled: !state.enabled });
  };
  return <div className="sys-rows" role="group" aria-label="AX210 插电无线性能">
    <div className="quick-row">
      <div>
        <div className="sys-row-label">AX210 插电关闭 MIMO 节能</div>
        <div className="sys-row-desc">默认关闭。插电切换为 No SMPS，拔电或关闭策略时恢复原值；仅在确认网卡和驱动匹配后操作。真实切换可能短暂断开 Wi-Fi。</div>
        <div className="sys-row-desc" role="status">
          {state ? `${state.power === 'ac' ? '插电' : state.power === 'battery' ? '电池' : '供电未知'} · 当前 ${label(state.registry_value)} · 原始 ${label(state.original_value)} · ${state.message || '等待服务检查'}` : '等待已安装硬件服务'}
        </div>
        {error && <div className="sys-row-desc" role="alert">未确认配置：{error}</div>}
      </div>
      <div className="sys-row-controls">
        <button className="toggle-btn" type="button" disabled={busy || !state || (!state.enabled && !state.supported) || !!error}
          aria-pressed={state?.enabled ?? false} onClick={toggle}>{state?.enabled ? '关闭并恢复' : '启用'}</button>
        {state?.restore_pending && !state.enabled &&
          <button type="button" className="toggle-btn" disabled={busy || !!error} onClick={() => void run({ op: 'mimo_retry_restore' })}>重试恢复</button>}
        <button type="button" className="toggle-btn" disabled={busy} onClick={() => void run({ op: 'mimo_status' })}>刷新</button>
      </div>
    </div>
  </div>;
};
