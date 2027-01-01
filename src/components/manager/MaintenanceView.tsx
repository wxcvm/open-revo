import { useCallback, useEffect, useRef, useState } from 'react';
import { RefreshCw, ShieldCheck } from 'lucide-react';
import { bytes } from '../monitor/ResourceChart';
import { manager, dateTime, textError } from './api';
import type { InstallResult, MaintenanceJob, MaintenanceLane, MaintenanceRequest, Protection, ProtectionResult, ShellPage, UpdateCatalog } from './api';
import { ProtectionSwitchPanel } from './ProtectionSwitchPanel';

export function useMaintenance<T>(lane: MaintenanceLane) {
  const [job, setJob] = useState<MaintenanceJob<T> | null>();
  const [problem, setProblem] = useState('');
  const [submitting, setSubmitting] = useState(false);
  const intent = useRef(false);
  const mounted = useRef(false);
  const revision = useRef(0);
  useEffect(() => {
    mounted.current = true;
    const version = ++revision.current;
    void manager.maintenance<T>(lane).then(value => {
      if (mounted.current && version === revision.current) setJob(value);
    }, error => {
      if (mounted.current && version === revision.current) {
        setProblem(textError(error)); setJob(null);
      }
    });
    return () => { mounted.current = false; revision.current++; };
  }, [lane]);

  const busy = submitting || job === undefined || job?.state === 'running';
  const start = async (action: MaintenanceRequest) => {
    if (intent.current || busy) return;
    intent.current = true;
    revision.current++;
    setSubmitting(true); setProblem('');
    try {
      const value = await manager.startMaintenance<T>(action);
      if (mounted.current) setJob(value);
    } catch (error) {
      if (mounted.current) setProblem(textError(error));
    } finally {
      intent.current = false;
      if (mounted.current) setSubmitting(false);
    }
  };
  const running = job?.state === 'running';
  useEffect(() => {
    if (!running) return;
    let live = true, timer = 0;
    const poll = async () => {
      if (document.hidden) { timer = window.setTimeout(poll, 3000); return; }
      try {
        const value = await manager.maintenance<T>(lane);
        if (!live) return;
        setJob(value); setProblem('');
        if (value?.state !== 'running') return;
      } catch (error) {
        if (!live) return;
        setProblem(textError(error));
      }
      if (live) timer = window.setTimeout(poll, 1500);
    };
    timer = window.setTimeout(poll, 700);
    return () => { live = false; window.clearTimeout(timer); };
  }, [lane, running, job?.id]);
  return { job, problem, busy, start };
}

export function JobNotice({ job, problem, running }: { job?: MaintenanceJob<unknown> | null; problem?: string; running: string }) {
  return <>
    {(problem || job?.error) && <p className="manager-error" role="alert">{problem || job?.error}</p>}
    {job?.state === 'running' && <p className="manager-notice" role="status">{running}</p>}
    {job?.state === 'canceled' && <p role="status">已取消，未提交这次操作。</p>}
  </>;
}

const when = (value: number | null | undefined) => value ? dateTime(value) : '未取得';
const toggle = (value: boolean | null | undefined) => value == null ? '未取得' : value ? '开启' : '关闭';
const blockText: Record<string, string> = {
  driver: '驱动或固件', optional: '选装更新', license: '需处理许可', interaction: '需要交互', exclusive: '需要独占安装',
};
const installText: Record<string, string> = {
  installed: 'Windows 报告已安装', partial: '完成但有错误', failed: '未安装', not_downloaded: '下载未完成',
};

function DefenderPanel({ open, revision = 0 }: { open: (page: ShellPage) => void; revision?: number }) {
  const task = useMaintenance<ProtectionResult>('protection');
  const [info, setInfo] = useState<Protection>();
  const [issue, setIssue] = useState('');
  const [reading, setReading] = useState(false);
  const live = useRef(false);
  const readingNow = useRef(false);
  const refresh = useCallback(async () => {
    if (readingNow.current) return;
    readingNow.current = true;
    setReading(true);
    try {
      const value = await manager.protection();
      if (live.current) { setInfo(value); setIssue(''); }
    } catch (error) {
      if (live.current) { setInfo(undefined); setIssue(textError(error)); }
    } finally {
      readingNow.current = false;
      if (live.current) setReading(false);
    }
  }, []);
  useEffect(() => {
    live.current = true;
    void refresh();
    return () => { live.current = false; };
  }, [refresh]);
  useEffect(() => {
    if (task.job?.state === 'complete') void refresh();
  }, [task.job?.finished_ms, task.job?.state, refresh]);
  useEffect(() => {
    if (revision > 0) void refresh();
  }, [revision, refresh]);
  const result = task.job?.result;
  const requestTime = result?.requested_ms;
  const start = result?.scan_type === 'FullScan' ? info?.full_start_ms : info?.quick_start_ms;
  const end = result?.scan_type === 'FullScan' ? info?.full_end_ms : info?.quick_end_ms;
  const recentEnd = requestTime != null && start != null && end != null && start >= requestTime - 1000 && end >= start;
  useEffect(() => {
    if (!requestTime || recentEnd) return;
    const timer = window.setInterval(() => {
      if (!document.hidden && Date.now() < requestTime + 4 * 3600_000) void refresh();
    }, 12000);
    return () => window.clearInterval(timer);
  }, [requestTime, recentEnd, refresh]);
  return <section className="resource-panel">
    <div className="resource-line"><h3><ShieldCheck size={18} /> Microsoft Defender</h3>
      <button className="toggle-btn" disabled={reading} onClick={() => void refresh()}>刷新防护状态</button>
    </div>
    <p>使用 Windows 自带引擎扫描和更新签名；Office、第三方杀毒软件等并不由此控制。</p>
    <div className="manager-data-pills">
      <span>防病毒 <b>{toggle(info?.enabled)}</b></span><span>实时保护 <b>{toggle(info?.realtime)}</b></span>
      <span>安全情报版本 <b>{info?.version || '未取得'}</b><small>{when(info?.signature_ms)}</small></span>
      <span>最近快速扫描完成 <b>{when(info?.quick_end_ms)}</b></span>
      <span>最近完整扫描完成 <b>{when(info?.full_end_ms)}</b></span>
    </div>
    <div className="resource-actions">
      <button type="button" className="toggle-btn active-indigo" disabled={task.busy || info?.enabled !== true}
        onClick={() => void task.start({ kind: 'defender_scan', full: false })}>快速扫描</button>
      <button type="button" className="toggle-btn" disabled={task.busy || info?.enabled !== true}
        onClick={() => void task.start({ kind: 'defender_scan', full: true })}>完整扫描</button>
      <button type="button" className="toggle-btn" disabled={task.busy || info?.enabled !== true}
        onClick={() => void task.start({ kind: 'defender_signatures' })}>更新病毒库</button>
      <button type="button" className="toggle-btn" onClick={() => open('security')}>原生防护详情</button>
    </div>
    <JobNotice {...task} running="正在等待 Defender 返回，切换页面不会取消扫描。" />
    {issue && <p className="manager-error" role="alert">Defender 状态：{issue}</p>}
    {result?.accepted && <p role="status">{recentEnd ? 'Defender 已报告相近时段的扫描结束：' + when(end) : 'Defender 接受了扫描请求，尚未读到新的扫描结束时间。'}</p>}
    {result?.after && <p role="status">{result.after === result.before ? '签名版本未变化：' + result.after : '签名版本变化：' + (result.before || '未知') + ' → ' + result.after}</p>}
    {info?.warning && <p className="manager-error">活动威胁列表未取得：{info.warning}</p>}
    {info?.threats && (info.threats.length ? <ul>{info.threats.map(t => <li key={t.id}>{t.name} · {t.executed ? 'Defender 记录已执行' : '未记录执行'}</li>)}</ul>
      : <p>本次 Defender 未返回活动威胁记录。</p>)}
  </section>;
}

function UpdatePanel({ open }: { open: (page: ShellPage) => void }) {
  const check = useMaintenance<UpdateCatalog>('updates');
  const install = useMaintenance<InstallResult>('install');
  const [selected, setSelected] = useState<string[]>([]);
  const found = check.job?.result;
  const busy = check.busy || install.busy;
  const installed = new Set(install.job?.result?.rows.filter(row => row.state === 'installed').map(row => row.key));
  useEffect(() => { setSelected([]); }, [check.job?.id, install.job?.result]);
  return <section className="resource-panel">
    <div className="resource-line"><h3><RefreshCw size={18} /> Windows 更新</h3><button className="toggle-btn" onClick={() => open('update')}>原生更新设置</button></div>
    <p>直接查询 Windows Update 服务，只下载和安装你明确选择、支持自动安装的软件更新，不主动重启。</p>
    <div className="resource-actions">
      <button className="toggle-btn active-indigo" disabled={busy} onClick={() => void check.start({ kind: 'find_updates' })}>在线检查更新</button>
      <button className="toggle-btn" disabled={busy || !check.job || !selected.length}
        onClick={() => check.job && void install.start({ kind: 'install_updates', catalog: check.job.id, keys: selected })}>下载并安装已选（{selected.length}/8）</button>
    </div>
    <JobNotice {...check} running="Windows 正在查询更新服务，等待其返回清单。" />
    <JobNotice {...install} running="Windows 正在等待确认、下载或安装更新。可切换页面查看其他信息。" />
    {found && <p role="status">{found.total === 0 && found.code === 2 ? 'Windows 未报告待安装更新。' :
      'Windows 返回 ' + found.total + ' 项 · 此处显示 ' + found.rows.length + ' 项' +
      (found.code === 3 || found.warning_count ? '（结果有警告或不完整）' : '')}</p>}
    {!!found?.rows.length && <div className="resource-table-wrap"><table className="resource-table manager-table">
      <thead><tr><th scope="col">更新</th><th scope="col">下载</th><th scope="col">选择</th></tr></thead>
      <tbody>{found.rows.map(row => <tr key={row.key}><td>{row.title}<small>{row.kb.map(kb => 'KB' + kb).join(' · ')}</small></td>
        <td>{row.downloaded ? '已缓存' : '至多 ' + bytes(row.max_bytes)}</td>
        <td>{installed.has(row.key) ? '已安装' : row.installable ? <input aria-label={'选择 ' + row.title} type="checkbox"
          checked={selected.includes(row.key)} disabled={busy || selected.length >= 8 && !selected.includes(row.key)}
          onChange={event => setSelected(keys => event.target.checked ? [...keys, row.key] : keys.filter(key => key !== row.key))} />
          : blockText[row.block] || row.block}</td></tr>)}</tbody>
    </table></div>}
    {install.job?.result && <div aria-label="安装回执">
      <h4>Windows 安装回执</h4>
      <ul>{install.job.result.rows.map(row => <li key={row.key}>{row.title} · {installText[row.state] || row.state}{row.hresult && ' · ' + row.hresult}</li>)}</ul>
      {install.job.result.reboot_required && <p role="status">Windows 报告仍需重启完成应用；OpenRevo 没有安排重启。</p>}
    </div>}
  </section>;
}

export function MaintenanceView({ open }: { open: (page: ShellPage) => void }) {
  const [protectionRevision, setProtectionRevision] = useState(0);
  return <div className="manager-stack">
    <DefenderPanel open={open} revision={protectionRevision} />
    <ProtectionSwitchPanel onChanged={() => setProtectionRevision(value => value + 1)} />
    <UpdatePanel open={open} />
  </div>;
}
