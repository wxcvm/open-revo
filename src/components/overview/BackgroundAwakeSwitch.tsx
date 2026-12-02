import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { MoonStar } from 'lucide-react';
import { ScreenOffButton } from './ScreenOffButton';

type EndReason = 'manual' | 'timer_elapsed' | 'system_sleep';
type AwakeStatus = {
  enabled: boolean;
  remaining_ms: number | null;
  duration_minutes: number | null;
  end_reason: EndReason | null;
  power_source: 'ac' | 'battery' | 'unknown';
  modern_standby: boolean | null;
  limited_on_battery: boolean;
  battery_session?: boolean;
  battery_confirmed?: boolean;
  battery_available?: boolean;
  battery_restore_error?: string | null;
};

const MAX_MINUTES = 1440;
const END_TEXT: Record<EndReason, string> = {
  manual: '已手动停止',
  timer_elapsed: '定时到期，已释放请求',
  system_sleep: '系统进入过睡眠，已停止；唤醒后不自动开启',
};
const HELP = '适用于各种后台任务。只请求阻止 Windows 空闲睡眠，不要求屏幕常亮；手动睡眠、合盖和低电保护仍由系统处理。';
const BATTERY_HELP = '限时延长当前电源计划的电池空闲睡眠时限，不改变自动关屏时间。结束后恢复原设置；已手动修改的时限不覆盖。';

export function BackgroundAwakeControl({ compact = false }: { compact?: boolean }) {
  const [status, setStatus] = useState<AwakeStatus>();
  const [choice, setChoice] = useState('30');
  const [custom, setCustom] = useState('90');
  const [batteryMode, setBatteryMode] = useState(false);
  const [until, setUntil] = useState<number | null>(null);
  const [seconds, setSeconds] = useState(0);
  const [pending, setPending] = useState(false);
  const [readFailed, setReadFailed] = useState(false);
  const [error, setError] = useState('');
  const alive = useRef(false);
  const inFlight = useRef(false);
  const revision = useRef(0);

  const bind = (value: AwakeStatus) => {
    setStatus(value);
    setReadFailed(false);
    const ms = value.enabled ? value.remaining_ms : null;
    setUntil(ms == null ? null : performance.now() + ms);
    setSeconds(ms == null ? 0 : Math.ceil(ms / 1000));
  };

  useEffect(() => {
    let disposed = false;
    let unsubscribe: (() => void) | undefined;
    alive.current = true;
    const read = async () => {
      if (disposed || inFlight.current || document.hidden) return;
      const version = ++revision.current;
      try {
        const value = await invoke<AwakeStatus>('get_background_awake_status');
        if (!disposed && version === revision.current) bind(value);
      } catch {
        if (!disposed && version === revision.current) {
          setStatus(undefined);
          setUntil(null);
          setReadFailed(true);
        }
      }
    };
    void read();
    void listen<AwakeStatus>('background-awake-status-changed', ({ payload }) => {
      if (!disposed) {
        revision.current++;
        bind(payload);
      }
    }).then(stop => { if (disposed) stop(); else unsubscribe = stop; }).catch(() => {});
    window.addEventListener('focus', read);
    document.addEventListener('visibilitychange', read);
    const refresh = window.setInterval(read, 6000);
    return () => {
      disposed = true;
      alive.current = false;
      unsubscribe?.();
      window.clearInterval(refresh);
      window.removeEventListener('focus', read);
      document.removeEventListener('visibilitychange', read);
    };
  }, []);

  useEffect(() => {
    if (until === null) return;
    const ticker = window.setInterval(() => {
      setSeconds(Math.max(0, Math.ceil((until - performance.now()) / 1000)));
    }, 1000);
    return () => window.clearInterval(ticker);
  }, [until]);

  const minutes = choice === '0' ? null : Number(choice === 'custom' ? custom : choice);
  const enabled = status?.enabled ?? false;
  const batteryActive = status?.battery_session ?? false;
  const valid = minutes === null ? !batteryMode : Number.isInteger(minutes) && minutes >= 1 && minutes <= MAX_MINUTES;
  const request = async (enable: boolean) => {
    if (!status || inFlight.current || (enable && !valid)) return;
    inFlight.current = true;
    revision.current++;
    setPending(true);
    setError('');
    try {
      await invoke<boolean>('set_background_awake', {
        enable, minutes: enable ? minutes : null,
        ...(enable && !enabled && batteryMode ? { batterySession: true } : {}),
      });
      if (alive.current && enable) setBatteryMode(false);
      const version = ++revision.current;
      const value = await invoke<AwakeStatus>('get_background_awake_status');
      if (alive.current && version === revision.current) bind(value);
    } catch (cause) {
      if (alive.current) setError(typeof cause === 'string' ? cause : cause instanceof Error ? cause.message : 'Windows 保活操作未确认');
    } finally {
      inFlight.current = false;
      if (alive.current) setPending(false);
    }
  };

  const countdown = [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, seconds % 60]
    .map(part => String(part).padStart(2, '0')).join(':');
  const label = pending ? '正在提交…' : !status ? readFailed ? 'Windows 状态暂未读到' : '正在读取 Windows 状态…' :
    enabled ? batteryActive ? `限时电池任务 · 剩余 ${countdown}` : until === null ? 'Windows 已接收请求 · 持续' : 'Windows 已接收请求 · 剩余 ' + countdown :
      status.end_reason ? END_TEXT[status.end_reason] : '保活未开启';
  const busy = pending || !status;
  const source = status?.power_source === 'ac' ? '接通电源' : status?.power_source === 'battery' ? '电池供电' : '供电状态未知';
  return <div className={compact ? 'awake-switch-wrap awake-control' : 'awake-control'}>
    {compact && <button type="button" className={'oem-switch-card' + (enabled ? ' active' : '')}
      aria-label="后台任务保活" aria-pressed={status ? enabled : undefined} disabled={busy || (!enabled && !valid)}
      onClick={() => void request(!enabled)} title={HELP}>
      <span className="oem-bracket-tl" /><span className="oem-bracket-tr" />
      <span className="oem-bracket-bl" /><span className="oem-bracket-br" />
      <span className="oem-icon-badge"><MoonStar className="w-4 h-4" /></span>
      <span className="oem-switch-title">后台任务保活</span>
      <small>{label}</small>
    </button>}
    <div className={compact ? 'awake-form' : 'resource-actions awake-form'}>
      <label>设置时长 <select aria-label="后台任务保活时长" value={choice} disabled={busy || batteryActive}
        onChange={event => setChoice(event.target.value)}>
        <option value="30">30 分钟</option><option value="120">2 小时</option>
        <option value="480">8 小时</option><option value="custom">自定义</option>
        <option value="0" disabled={batteryMode}>持续（本次会话）</option>
      </select></label>
      {choice === 'custom' && <label>
        分钟 <input type="number" aria-label="自定义保活分钟数" min={1} max={MAX_MINUTES} step={1}
          value={custom} disabled={busy || batteryActive} aria-invalid={!valid} onChange={event => setCustom(event.target.value)} />
      </label>}
      {status?.battery_available && <label title={BATTERY_HELP}>
        <input type="checkbox" checked={enabled ? batteryActive : batteryMode} disabled={busy || enabled} onChange={event => {
          setBatteryMode(event.target.checked);
          if (event.target.checked && choice === '0') setChoice('30');
        }} /> 限时电池任务
      </label>}
      {!compact && <button type="button" className="toggle-btn active-indigo" disabled={busy || (!enabled && !valid)}
        onClick={() => void request(!enabled)}>{enabled ? '停止保活' : '开启保活'}</button>}
      {enabled && !batteryActive && <button type="button" className="toggle-btn"
        disabled={busy || !valid} onClick={() => void request(true)}>{minutes === null ? '申请持续保活' : '从现在重新计时'}</button>}
      {!compact && <ScreenOffButton variant="manager" />}
    </div>
    {!valid && <small>请输入 1–{MAX_MINUTES} 的整数分钟。</small>}
    {!compact && <p role="status">{label}</p>}
    {status && <small className="awake-power-context">
      {source}{status.modern_standby && ' · S0 现代待机'}
      {status.limited_on_battery && ' · 到达系统空闲睡眠时限后，Windows 仍可能在 5 分钟后撤销请求；长任务接电运行'}
    </small>}
    {batteryActive && <small className="awake-power-context">{status?.battery_confirmed
      ? '已从 Windows 读回并确认当前计划的电池睡眠时限。' : '当前计划或电池时限已变化，电池保活效果未确认。'}</small>}
    {!enabled && batteryMode && <small className="awake-power-context">{BATTERY_HELP}</small>}
    {status?.battery_restore_error && <div className="awake-error">
      <small>电池睡眠设置恢复待处理：{status.battery_restore_error}</small>
      {!enabled && <button type="button" className="toggle-btn" disabled={busy} onClick={() => void request(false)}>重试恢复</button>}
    </div>}
    {!compact && <small className="awake-power-context">{HELP} 退出 OpenRevo 会释放请求。</small>}
    {!compact && status?.modern_standby && <small className="awake-power-context">
      S0 设备请用「黑屏」：不发送待机指令，不关闭背光，点击黑屏或按 Esc 退出。
    </small>}
    {error && <small className="awake-error" role="alert">{error}</small>}
  </div>;
}

export function BackgroundAwakeSwitch() {
  return <BackgroundAwakeControl compact />;
}
