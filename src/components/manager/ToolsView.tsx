import { useCallback, useEffect, useRef, useState } from 'react';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { AppWindow, Calculator, PanelTop, Pin, ScanLine, Volume2, VolumeX } from 'lucide-react';
import { BackgroundAwakeControl } from '../overview/BackgroundAwakeSwitch';
import { bytes } from '../monitor/ResourceChart';
import { dateTime, manager, textError } from './api';
import type { Association, ControlSnapshot, Health, PopupAction, Popups, Tool, ToolAction } from './api';

const nativeTools: { key: Tool; label: string; icon: typeof Calculator }[] = [
  { key: 'capture', label: '截图', icon: ScanLine },
  { key: 'calculator', label: '计算器', icon: Calculator },
  { key: 'task_manager', label: '任务管理器', icon: AppWindow },
];

function useTool() {
  const [error, setError] = useState('');
  const launch = (action: ToolAction) => {
    setError('');
    void manager.tools(action).catch(e => setError(textError(e)));
  };
  return { launch, error };
}

function PopupCenter() {
  const [data, setData] = useState<Popups>();
  const [error, setError] = useState('');
  const [pending, setPending] = useState(false);
  const [minutes, setMinutes] = useState(30);
  const live = useRef(false);
  const busy = useRef(false);
  const refresh = useCallback(async (action?: PopupAction) => {
    if (busy.current) return;
    busy.current = true;
    if (action) setPending(true);
    try {
      const value = await manager.popups(action);
      if (live.current) { setData(value); setError(''); }
    } catch (cause) { if (live.current) setError(textError(cause)); }
    finally {
      busy.current = false;
      if (live.current && action) setPending(false);
    }
  }, []);
  useEffect(() => {
    live.current = true;
    void refresh();
    const timer = window.setInterval(() => { if (!document.hidden) void refresh(); }, 4000);
    return () => { live.current = false; window.clearInterval(timer); };
  }, [refresh]);
  return <section className="resource-panel">
    <div className="resource-line"><h3><AppWindow size={18} /> 弹窗管理</h3>
      <button className="toggle-btn" disabled={pending} onClick={() => void refresh()}>重新识别窗口</button></div>
    <p>仅列出当前桌面普通应用的有标题弹出窗口和工具窗口。单次暂停是最小化，30 分钟后尝试恢复；规则只匹配同一程序、窗口类别和完整标题，不拦全部弹窗。</p>
    <div className="resource-actions"><label>同类规则时长 <select value={minutes} onChange={e => setMinutes(Number(e.target.value))}>
      <option value={10}>10 分钟</option><option value={30}>30 分钟</option><option value={60}>1 小时</option><option value={120}>2 小时</option>
    </select></label><small>不关闭进程，不读取输入，退出 OpenRevo 清除本次规则。</small></div>
    {(error || data?.problem) && <p className="manager-error" role="alert">{error || data?.problem}</p>}
    {!data && !error && <p role="status">正在读取可操作窗口…</p>}
    {data && !data.visible.length && <p>未识别到符合条件的可见弹窗。</p>}
    {!!data?.visible.length && <ul className="manager-tool-list">{data.visible.map(row => <li key={row.id}>
      <div><b>{row.title}</b><small>{row.app} · {row.class}</small></div>
      <div className="resource-actions">
        <button className="toggle-btn" disabled={pending} onClick={() => void refresh({ kind: 'pause', id: row.id })}>暂停这一个</button>
        <button className="toggle-btn" disabled={pending} onClick={() => void refresh({ kind: 'arm', id: row.id, minutes })}>限时减少同类弹窗</button>
      </div>
    </li>)}</ul>}
    {!!data?.rules.length && <><h4>活动规则</h4><ul className="manager-tool-list">{data.rules.map(row => <li key={row.id}>
      <div><b>{row.title}</b><small>{row.app} · {row.expires_ms && dateTime(row.expires_ms)} 到期</small></div>
      <button className="toggle-btn" disabled={pending} onClick={() => void refresh({ kind: 'stop', id: row.id })}>结束规则并恢复</button>
    </li>)}</ul></>}
    {!!data?.paused.length && <><h4>已观察到最小化</h4><ul className="manager-tool-list">{data.paused.map(row => <li key={row.id}>
      <div><b>{row.title}</b><small>{row.app} · {row.expires_ms && dateTime(row.expires_ms)} 到期</small></div>
      {!data.rules.some(rule => rule.app === row.app && rule.title === row.title && rule.class === row.class) &&
        <button className="toggle-btn" disabled={pending} onClick={() => void refresh({ kind: 'restore', id: row.id })}>恢复窗口</button>}
    </li>)}</ul></>}
  </section>;
}

function Utilities() {
  const [amount, setAmount] = useState('1');
  const [from, setFrom] = useState(1024 ** 3);
  const [to, setTo] = useState(1024 ** 2);
  const [text, setText] = useState('');
  const [result, setResult] = useState('');
  const [hashing, setHashing] = useState(false);
  const [error, setError] = useState('');
  const units = [['B', 1], ['KB', 1000], ['MB', 1000 ** 2], ['GB', 1000 ** 3], ['KiB', 1024], ['MiB', 1024 ** 2], ['GiB', 1024 ** 3]] as const;
  const parsed = amount.trim() ? Number(amount) : NaN;
  const converted = parsed * from / to;
  const generate = async () => {
    setHashing(true); setError(''); setResult('');
    try {
      const hash = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text));
      setResult(Array.from(new Uint8Array(hash), b => b.toString(16).padStart(2, '0')).join(''));
    } catch (e) { setError(textError(e)); }
    finally { setHashing(false); }
  };
  return <div className="manager-card-grid">
    <section className="resource-panel"><h3><Calculator size={18} /> 容量换算</h3>
      <div className="resource-actions">
        <input aria-label="要换算的容量" type="number" min="0" step="any" value={amount} onChange={e => setAmount(e.target.value)} />
        <select aria-label="源容量单位" value={from} onChange={e => setFrom(Number(e.target.value))}>{units.map(([name, value]) =>
          <option key={name} value={value}>{name}</option>)}</select>
        <select aria-label="目标容量单位" value={to} onChange={e => setTo(Number(e.target.value))}>{units.map(([name, value]) =>
          <option key={name} value={value}>{name}</option>)}</select>
      </div>
      <p role="status">{Number.isFinite(converted) && converted >= 0 ? converted.toLocaleString('zh-CN', { maximumSignificantDigits: 12 }) +
        ' ' + units.find(([, factor]) => factor === to)?.[0] : '输入有效的非负数。'}</p>
    </section>
    <section className="resource-panel"><h3>文本校验</h3>
      <label>输入文本 <textarea className="resource-search" aria-label="计算 SHA-256 的文本" maxLength={100_000} rows={2} disabled={hashing}
        value={text} onChange={e => { setText(e.target.value); setResult(''); }} /></label>
      <div className="resource-actions"><button className="toggle-btn" disabled={hashing} onClick={() => void generate()}>计算 SHA-256</button>
        <small>{new TextEncoder().encode(text).length.toLocaleString()} 个 UTF-8 字节；全文在本机计算</small></div>
      {result && <p className="manager-path" role="status">{result}</p>}
      {error && <p className="manager-error" role="alert">{error}</p>}
    </section>
  </div>;
}

function DefaultApps() {
  const tool = useTool();
  const [rows, setRows] = useState<Association[]>();
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const load = async () => {
    setLoading(true); setError('');
    try { setRows(await manager.associations()); }
    catch (e) { setError(textError(e)); }
    finally { setLoading(false); }
  };
  return <section className="resource-panel"><h3>默认应用关联</h3>
    <p>查询 Windows 为常见协议与文件类型返回的处理程序。改动由 Windows 默认应用界面处理。</p>
    <div className="resource-actions"><button className="toggle-btn" disabled={loading} onClick={() => void load()}>读取关联</button>
      <button className="toggle-btn" onClick={() => tool.launch({ kind: 'launch', tool: 'default_apps' })}>Windows 默认应用</button>
    </div>
    {rows && <div className="manager-data-pills">{rows.map(row => <span key={row.kind}>{row.kind} <b>{row.name ?? row.prog_id ?? '未读到'}</b></span>)}</div>}
    {(error || tool.error) && <p className="manager-error" role="alert">{error || tool.error}</p>}
  </section>;
}

export function ToolsView() {
  const tool = useTool();
  return <div className="manager-stack">
    <section className="resource-panel">
      <div className="resource-line"><h3><PanelTop size={18} /> 桌面工具箱</h3>
        <button className="toggle-btn active-indigo" onClick={() => tool.launch({ kind: 'open_toolbar' })}><Pin size={16} /> 打开桌面工具栏</button></div>
      <div className="resource-actions">{nativeTools.map(({ key, label, icon: Icon }) => <button className="toggle-btn" key={key}
        onClick={() => tool.launch({ kind: 'launch', tool: key })}><Icon size={16} /> {label}</button>)}</div>
      {tool.error && <p className="manager-error" role="alert">{tool.error}</p>}
    </section>
    <PopupCenter /><Utilities /><DefaultApps />
  </div>;
}

export function DesktopToolbar() {
  const tool = useTool();
  const [health, setHealth] = useState<Health>();
  const [audio, setAudio] = useState<ControlSnapshot['audio']['value']>();
  const [error, setError] = useState('');
  const [pending, setPending] = useState(false);
  const mutating = useRef(false);
  const alive = useRef(false);
  useEffect(() => {
    alive.current = true;
    const update = () => {
      if (document.hidden) return;
      void manager.health().then(value => { if (alive.current) setHealth(value); }, () => { if (alive.current) setHealth(undefined); });
      if (!mutating.current) void manager.quickControls().then(value => {
        if (alive.current && !mutating.current) setAudio(value.audio.value);
      }, () => { if (alive.current && !mutating.current) setAudio(undefined); });
    };
    update();
    const timer = window.setInterval(update, 9000);
    return () => { alive.current = false; window.clearInterval(timer); };
  }, []);
  const mute = async () => {
    if (!audio || mutating.current) return;
    mutating.current = true; setPending(true); setError('');
    try {
      const snapshot = await manager.setQuickControl({ kind: 'mute', device: audio.device, expected: audio.muted, muted: !audio.muted });
      if (alive.current) setAudio(snapshot.audio.value);
    } catch (e) { if (alive.current) setError(textError(e)); }
    finally { mutating.current = false; if (alive.current) setPending(false); }
  };
  return <main className="manager-toolbar">
    <header className="resource-line"><h3><Pin size={15} /> OpenRevo 桌面工具栏</h3>
      <div className="resource-actions">
        <button className="toggle-btn" onClick={() => tool.launch({ kind: 'open_manager' })}>管理中心</button>
        <button className="toggle-btn" onClick={() => void getCurrentWindow().hide().catch(e => setError(textError(e)))}>隐藏</button>
      </div></header>
    <div className="resource-actions">{nativeTools.map(({ key, label, icon: Icon }) => <button className="toggle-btn" key={key}
      onClick={() => tool.launch({ kind: 'launch', tool: key })}><Icon size={15} /> {label}</button>)}
      <button className="toggle-btn" aria-pressed={audio?.muted} disabled={pending || !audio} onClick={() => void mute()}>
        {audio?.muted ? <VolumeX size={15} /> : <Volume2 size={15} />} {audio?.muted ? '取消静音' : '静音'}
      </button><small>可用内存 {bytes(health?.memory?.available)}</small>
    </div>
    <BackgroundAwakeControl compact />
    {(error || tool.error) && <p className="manager-error" role="alert">{error || tool.error}</p>}
  </main>;
}
