import { useEffect, useState } from 'react';
import { Activity, BatteryCharging, Cpu, MemoryStick } from 'lucide-react';
import { bytes } from '../monitor/ResourceChart';
import { manager, textError, type HardwareSummary } from './api';

function percent(value?: number | null) {
  return value == null ? '未取得' : value + '%';
}

export function HardwareOverview() {
  const [data, setData] = useState<HardwareSummary>();
  const [error, setError] = useState('');
  useEffect(() => {
    let stopped = false, pending = false, timer = 0;
    const tick = async () => {
      if (stopped || pending || document.hidden) return;
      pending = true;
      try {
        const snapshot = await manager.hardwareOverview();
        if (!stopped && !document.hidden) { setData(snapshot); setError(''); }
      } catch (cause) {
        if (!stopped && !document.hidden) { setData(undefined); setError(textError(cause)); }
      } finally {
        pending = false;
        if (!stopped && !document.hidden) timer = window.setTimeout(() => void tick(), 1500);
      }
    };
    const visibility = () => {
      window.clearTimeout(timer);
      if (!document.hidden) void tick();
    };
    document.addEventListener('visibilitychange', visibility);
    void tick();
    return () => {
      stopped = true;
      window.clearTimeout(timer);
      document.removeEventListener('visibilitychange', visibility);
    };
  }, []);
  return <section className="manager-stack" aria-label="硬件状态总览">
    <section className="resource-panel manager-heading">
      <h2>硬件状态总览</h2>
      <p>Windows 实时读数 · 普通权限查看。风扇、充电阈值和功耗调校保留在完整硬件面板。</p>
      {error ? <p role="alert" className="manager-error">硬件状态读取失败：{error}</p> :
        !data && <p role="status">正在读入首个采样…</p>}
    </section>
    <div className="manager-card-grid">
      <section className="resource-panel manager-card"><h3><Cpu size={18} /> CPU 使用率</h3>
        <strong>{percent(data?.cpu_percent)}</strong><p>{data?.cpu_name ?? 'Windows 处理器计时'}</p>
      </section>
      <section className="resource-panel manager-card"><h3><Activity size={18} /> GPU 3D 使用率</h3>
        <strong>{percent(data?.gpu_3d_percent)}</strong><p>Windows WDDM 3D 引擎统计；没有有效采样时不显示为 0%。</p>
      </section>
      <section className="resource-panel manager-card"><h3><MemoryStick size={18} /> 物理内存</h3>
        <strong>{percent(data?.memory?.percent_load)}</strong>
        <p>{data?.memory ? bytes(data.memory.free_mb * 2 ** 20) + ' 可用 / ' + bytes(data.memory.total_mb * 2 ** 20) : 'Windows 内存状态'}</p>
      </section>
      <section className="resource-panel manager-card"><h3><BatteryCharging size={18} /> 电池</h3>
        <strong>{percent(data?.battery_percent)}</strong>
        <p>{data?.on_ac == null ? '供电状态未知' : data.on_ac ? '已接外部电源' : '电池供电'}</p>
      </section>
    </div>
  </section>;
}
