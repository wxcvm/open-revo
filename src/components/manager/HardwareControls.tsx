import { useEffect, useRef, useState } from 'react';
import { manager, textError, type HardwareAction, type HardwareReadback } from './api';

const timers = [0, 10, 15, 20, 30, 45, 60, 120, 300, 600, 1200, 1800, 3600, 7200, 10800];
const limits = [60, 70, 80, 85, 90, 95, 100];
const timerName = (n: number) => n === 0 ? '常亮' : n % 60 ? n + ' 秒' : n / 60 + ' 分钟';
const limitName = (n: number) => n === 100 ? '关闭上限（满充）' : n + '%';

export function HardwareControls() {
  const [data, setData] = useState<HardwareReadback>();
  const [pending, setPending] = useState(false);
  const [message, setMessage] = useState('');
  const [error, setError] = useState('');
  const [delay, setDelay] = useState(0);
  const [limit, setLimit] = useState(100);
  const busy = useRef(false);

  async function run(action: HardwareAction) {
    if (busy.current) return;
    busy.current = true;
    setPending(true);
    setError('');
    setMessage('');
    try {
      const next = await manager.service(action);
      setData(next);
      setDelay(next.timer ?? 0);
      setLimit(next.charge?.[0] === 1 ? next.charge[1] : 100);
      setMessage((action.op === 'status' ? '读数更新于 ' : '已回读确认 · ') + new Date().toLocaleTimeString());
    } catch (cause) {
      setData(undefined);
      setError(textError(cause));
    } finally {
      setPending(false);
      busy.current = false;
    }
  }
  useEffect(() => { void run({ op: 'status' }); }, []);
  const timer = data?.timer, charge = data?.charge;
  const currentLimit = charge?.[0] === 1 ? charge[1] : 100;

  return <section className="resource-panel manager-stack" aria-label="日常硬件控制">
    <div className="resource-line">
      <h3>日常硬件控制</h3>
      <button type="button" className="toggle-btn" disabled={pending} onClick={() => void run({ op: 'status' })}>刷新硬件读数</button>
    </div>
    {error && <p role="alert" className="manager-error">{error}</p>}
    <p role="status">{pending ? '正在等待硬件回读…' : message}</p>
    {data && <>
      <p>原生服务 · P916F-STX · {data.fans ? '风扇 1：' + data.fans[0] + ' RPM · 风扇 2：' + data.fans[1] + ' RPM' : '风扇转速未取得'}</p>
      {data.mode != null && <div className="resource-actions">固件模式
        {([2, 3] as const).map(value => <button type="button" key={value} aria-pressed={data.mode === value}
          className={'toggle-btn' + (data.mode === value ? ' active-indigo' : '')}
          disabled={pending || data.mode === value}
          onClick={() => void run({ op: 'mode', expected: data.mode!, value })}>{value === 2 ? '均衡' : '性能'}</button>)}
      </div>}
      {timer != null && <div className="resource-actions">
        <label>背光延时 <select value={delay} disabled={pending} onChange={e => setDelay(Number(e.target.value))}>
          {!timers.includes(timer) && <option disabled value={timer}>{timerName(timer)}</option>}
          {timers.map(n => <option key={n} value={n}>{timerName(n)}</option>)}
        </select></label>
        <button type="button" className="toggle-btn" disabled={pending || delay === timer}
          onClick={() => void run({ op: 'timer', expected: timer, seconds: delay })}>应用延时</button>
      </div>}
      {charge && <>
        <div className="resource-actions">
          <label>充电上限 <select value={limit} disabled={pending} onChange={e => setLimit(Number(e.target.value))}>
            {!limits.includes(currentLimit) && <option disabled value={currentLimit}>{limitName(currentLimit)}</option>}
            {limits.map(n => <option key={n} value={n}>{limitName(n)}</option>)}
          </select></label>
          <button type="button" className="toggle-btn" disabled={pending || limit === currentLimit}
            onClick={() => void run({ op: 'charge', enabled: charge[0], first: charge[1], second: charge[2], limit })}>应用充电上限</button>
        </div>
        <p>当前：{limitName(currentLimit)}。关闭上限会清除原阈值，恢复时需重新设置。</p>
      </>}
      {data.warnings.map(w => <p className="manager-error" key={w}>{w}</p>)}
    </>}
  </section>;
}
