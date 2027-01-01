import { useCallback, useEffect, useRef, useState } from 'react';
import { Power, RefreshCw, RotateCcw, ShieldOff } from 'lucide-react';
import { dateTime, manager, textError } from './api';
import type { ProtectionSwitchAction, ProtectionSwitchOutcome, ProtectionSwitchState, ProtectionSwitchStatus } from './api';

const statusText: Record<ProtectionSwitchStatus, string> = {
  disabled: '已长期关闭',
  realtime_off: '实时保护已关闭 · 引擎仍启用',
  pending_effect: '配置已写入 · 尚未生效',
  partial: '配置不完整',
  external_off: '系统当前未启用',
  enabled: '未关闭本功能',
  unknown: '未确认',
};

const onOff = (value: boolean | null | undefined) => value == null ? '未取得' : value ? '开启' : '关闭';
const startText = (value: number | null | undefined) => {
  switch (value) {
    case 0: return '引导';
    case 1: return '系统';
    case 2: return '自动';
    case 3: return '手动';
    case 4: return '禁用';
    default: return '未取得';
  }
};

function summarize(outcome: ProtectionSwitchOutcome): string {
  const state = outcome.state;
  const rebootNote = outcome.reboot_required ? ' WinDefend 服务仍在运行，重启 Windows 后按禁用启动类型停用。' : '';
  if (outcome.action === 'disable') {
    switch (state.status) {
      case 'disabled':
        return '配置已写入并回读：Defender 防病毒与实时保护均报告关闭。' + rebootNote;
      case 'realtime_off':
        return state.antivirus_enabled == null
          ? '配置已写入并回读：实时保护已关闭；防病毒引擎状态未取得。' + rebootNote
          : '配置已写入并回读：实时保护已关闭，但防病毒引擎仍报告启用；此 Windows 版本可能不接受防病毒关闭策略，或需要重启。' + rebootNote;
      case 'pending_effect':
        return state.realtime_enabled == null
          ? '配置已写入，但未能读取 Defender 当前状态；请查看下方读数提示，稍后刷新核对。'
          : '配置已写入，但 Defender 仍报告实时保护开启。请重启 Windows 后刷新核对；若仍开启，说明系统策略或篡改防护忽略了写入。';
      case 'partial':
        return '配置未完整写入，已保留原值备份供恢复；请查看下方提示并重新核对。';
      default:
        return '操作已返回，当前开关状态：' + statusText[state.status];
    }
  }
  if (state.status === 'enabled') return '原值已还原，Defender 防病毒与实时保护当前报告开启。';
  if (state.status === 'external_off') return '原值已还原；系统当前仍未启用 Defender（可能由此前已有策略或第三方安全软件接管）。';
  if (state.status === 'disabled' || state.status === 'realtime_off' || state.status === 'pending_effect') {
    return '原值已写回，但备份中的原值本身即为关闭配置，当前状态：' + statusText[state.status] + '。';
  }
  return '原值已还原；Windows 当前读数尚未恢复，可稍后刷新核对；若 WinDefend 服务处于停止状态，重启 Windows 后可恢复运行。';
}

export function ProtectionSwitchPanel({ onChanged }: { onChanged?: () => void }) {
  const [state, setState] = useState<ProtectionSwitchState>();
  const [loadError, setLoadError] = useState('');
  const [issue, setIssue] = useState('');
  const [outcome, setOutcome] = useState<ProtectionSwitchOutcome>();
  const [reading, setReading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [confirming, setConfirming] = useState<ProtectionSwitchAction | null>(null);
  const live = useRef(false);
  const readingNow = useRef(false);
  const busyNow = useRef(false);

  const refresh = useCallback(async () => {
    if (readingNow.current) return;
    readingNow.current = true;
    setReading(true);
    try {
      const value = await manager.protectionSwitchState();
      if (live.current) { setState(value); setLoadError(''); }
    } catch (error) {
      if (live.current) setLoadError(textError(error));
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
    if (!confirming) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape' && !busyNow.current) setConfirming(null);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [confirming]);

  const run = async (action: ProtectionSwitchAction) => {
    if (busyNow.current) return;
    busyNow.current = true;
    setBusy(true);
    setIssue('');
    try {
      const value = await manager.applyProtectionSwitch(action);
      if (live.current) {
        setState(value.state);
        setOutcome(value);
        setLoadError('');
        onChanged?.();
      }
    } catch (error) {
      if (live.current) setIssue(textError(error));
      void refresh();
    } finally {
      busyNow.current = false;
      if (live.current) { setBusy(false); setConfirming(null); }
    }
  };

  const tamperBlocked = state?.tamper_protected === true;
  const canDisable = !!state && state.supported && !tamperBlocked && !state.policy_configured;

  return <section className="resource-panel" aria-label="Windows 防护长期开关">
    <div className="resource-line"><h3><Power size={18} /> Windows 防护长期开关</h3>
      <button type="button" className="toggle-btn" disabled={reading || busy} onClick={() => void refresh()}>
        <RefreshCw size={14} /> 刷新开关状态
      </button>
    </div>
    <p>通过 Windows 本机策略与服务启动类型长期关闭 Microsoft Defender 的防病毒和实时保护。写入前先备份原值，可随时恢复；不修改防火墙、第三方安全软件或驱动，也不绕过篡改防护。Windows 功能更新或其他安全产品可能改回设置；标准权限下执行时会请求 Windows 管理员确认（UAC）。</p>
    <div className="manager-data-pills">
      <span>开关状态 <b>{state ? statusText[state.status] : '读取中'}</b></span>
      <span>篡改防护 <b>{state ? onOff(state.tamper_protected) : '读取中'}</b></span>
      <span>防病毒引擎 <b>{state ? onOff(state.antivirus_enabled) : '未取得'}</b></span>
      <span>实时保护 <b>{state ? onOff(state.realtime_enabled) : '未取得'}</b></span>
      <span>防病毒策略 <b>{state ? (state.policy_antivirus ? '已写入' : '未写入') : '未取得'}</b></span>
      <span>实时保护策略 <b>{state ? (state.policy_realtime ? '已写入' : '未写入') : '未取得'}</b></span>
      {state?.backup_present && <span>原值备份 <b>{state.backup_ms ? dateTime(state.backup_ms) : '已保存'}</b></span>}
      {state?.services.map(service => <span key={service.name}>{service.name} 启动类型 <b>{service.exists ? startText(service.start) : '不存在'}</b>
        {service.original_start != null && <small>原值 {startText(service.original_start)}</small>}</span>)}
    </div>
    <div className="resource-actions">
      <button type="button" className="toggle-btn danger" disabled={busy || reading || !canDisable}
        onClick={() => { setIssue(''); setConfirming('disable'); }}>
        <ShieldOff size={14} /> 长期关闭 Windows 防护
      </button>
      {state?.managed && <button type="button" className="toggle-btn" disabled={busy || reading}
        onClick={() => { setIssue(''); setConfirming('restore'); }}>
        <RotateCcw size={14} /> 恢复 Windows 防护
      </button>}
    </div>
    {loadError && <p className="manager-error" role="alert">开关状态：{loadError}</p>}
    {state?.problem && <p className="manager-error" role="alert">Defender 读数：{state.problem}</p>}
    {tamperBlocked && <p className="manager-error" role="alert">Windows 篡改防护正在开启：系统会忽略策略或脚本对 Defender 的关闭请求。请先在「Windows 安全中心 → 病毒和威胁防护 → 管理设置」手动关闭篡改防护，再回到本页刷新；关闭前本功能不会写入。</p>}
    {issue && <p className="manager-error" role="alert">{issue}</p>}
    {outcome && <div className="manager-notice" role="status" aria-label="防护开关回执">
      <p>{summarize(outcome)}</p>
      {outcome.fallback_used && <p>未找到原值备份：仅移除了本功能写入的策略值，并把被禁用的服务恢复为 Windows 默认启动类型。</p>}
      {outcome.warnings.map((warning, index) => <p key={index}><strong>提示：</strong>{warning}</p>)}
      {outcome.changed.length > 0 && <details>
        <summary>{outcome.action === 'disable' ? '本次写入的项目' : '本次还原的项目'}（{outcome.changed.length}）</summary>
        <ul className="manager-preview-list">{outcome.changed.map((item, index) => <li key={index}>{item}</li>)}</ul>
      </details>}
    </div>}
    {confirming && <div className="sys-modal-backdrop manager-modal" role="presentation">
      <section className={confirming === 'disable' ? 'sys-modal-card danger' : 'sys-modal-card'} role="dialog" aria-modal="true" aria-labelledby="protection-switch-title">
        <header className="sys-modal-header">
          <h2 id="protection-switch-title" className="sys-modal-title">{confirming === 'disable' ? '长期关闭 Windows 防护？' : '恢复 Windows 防护？'}</h2>
        </header>
        <div className="sys-modal-body">
          {confirming === 'disable' ? <>
            <p>将请求管理员权限，并把以下 Windows Defender 设置写入本机。原值会先备份到本机 OpenRevoManager 目录，可用「恢复 Windows 防护」还原。</p>
            <ul className="sys-modal-list">
              <li>防病毒策略：DisableAntiSpyware、DisableAntiVirus 设为 1</li>
              <li>实时保护策略：DisableRealtimeMonitoring、DisableBehaviorMonitoring、DisableOnAccessProtection、DisableScanOnRealtimeEnable、DisableIOAVProtection 设为 1</li>
              <li>服务启动类型：WinDefend、WdNisSvc、Sense（若存在）设为禁用，重启后按此启动类型停用</li>
            </ul>
            <p>仅影响 Microsoft Defender 防病毒与实时保护，不修改防火墙、第三方安全软件或驱动；不绕过篡改防护。部分设置需重启 Windows 后才生效，Windows 更新可能重置这些设置。</p>
          </> : <p>将按本机保存的原值备份还原上述策略值和服务启动类型；如果备份不存在，只移除本功能写入的值，并把被禁用的服务恢复为 Windows 默认启动类型（WinDefend 自动，WdNisSvc / Sense 手动）。</p>}
        </div>
        <footer className="sys-modal-actions">
          <button type="button" className="toggle-btn" disabled={busy} onClick={() => setConfirming(null)}>取消</button>
          <button type="button" className={confirming === 'disable' ? 'toggle-btn btn-danger-solid' : 'toggle-btn active-emerald'} disabled={busy}
            onClick={() => void run(confirming)}>
            {busy ? '等待 Windows 确认…' : confirming === 'disable' ? '确认关闭并继续' : '确认恢复'}
          </button>
        </footer>
      </section>
    </div>}
  </section>;
}
