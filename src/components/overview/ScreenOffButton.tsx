import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Moon } from 'lucide-react';

type Mode = 'blank' | 'monitor_power_off';
type Variant = 'hardware' | 'drawer' | 'manager';
const HELP = {
  blank: '只显示黑色，不关闭背光，也不向 Windows 发送待机命令。点击黑屏或按 Esc 退出。需要任务持续运行时，请先开启「后台任务保活」。',
  monitor_power_off: '关闭显示器，不更改系统睡眠时限。需要任务持续运行时，请先开启「后台任务保活」。',
};

export function ScreenOffButton({ variant }: { variant: Variant }) {
  const [mode, setMode] = useState<Mode>();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState('');
  const inFlight = useRef(false);
  useEffect(() => {
    let alive = true;
    void invoke<Mode>('get_screen_off_mode').then((value) => {
      if (alive) setMode(value);
    }).catch(() => {});
    return () => { alive = false; };
  }, []);

  const request = async () => {
    if (inFlight.current) return;
    inFlight.current = true;
    setPending(true);
    setError('');
    try {
      // The backend always checks the platform, even if the label lookup failed.
      await invoke('turn_off_screen');
    } catch (cause) {
      setError(typeof cause === 'string' ? cause : '屏幕操作未完成，请重试。');
    } finally {
      inFlight.current = false;
      setPending(false);
    }
  };

  const label = mode === 'blank' ? '黑屏' : mode === 'monitor_power_off' ? '关闭显示器' : '屏幕控制';
  return <>
    <button
      type="button"
      className={variant === 'hardware' ? 'oem-switch-card' : variant === 'drawer' ? 'm-quick-btn' : 'toggle-btn'}
      onClick={() => void request()}
      aria-label={label}
      aria-busy={pending}
      disabled={pending}
      title={mode ? HELP[mode] : undefined}
    >
      {variant === 'hardware' && <>
        <span className="oem-bracket-tl" /><span className="oem-bracket-tr" />
        <span className="oem-bracket-bl" /><span className="oem-bracket-br" />
        <span className="oem-icon-badge"><Moon className="w-4 h-4" aria-hidden /></span>
      </>}
      {variant === 'drawer' && <Moon size={16} aria-hidden />}
      <span className={variant === 'hardware' ? 'oem-switch-title' : variant === 'drawer' ? 'm-quick-btn-label' : undefined}>{label}</span>
    </button>
    {error && <small className="awake-error" role="alert">{error}</small>}
  </>;
}
