import { useEffect, useState } from 'react';
import { manager, type Health, type Session } from './api';

const gib = (bytes: number | null) => bytes == null ? '未读到' : (bytes / 2 ** 30).toFixed(1) + ' GiB';

export function RecoveryView() {
  const [session, setSession] = useState<Session>();
  const [health, setHealth] = useState<Health>();
  const [error, setError] = useState('');
  const [refresh, setRefresh] = useState(0);
  const [loading, setLoading] = useState(true);
  useEffect(() => {
    let active = true;
    void manager.session().then(
      result => { if (active) setSession(result); },
      cause => { if (active) setError(String(cause)); },
    );
    return () => { active = false; };
  }, []);
  useEffect(() => {
    let active = true;
    setLoading(true);
    setError('');
    void manager.health().then(
      result => { if (active) setHealth(result); },
      cause => { if (active) setError(String(cause)); },
    ).finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [refresh]);
  return <div className="manager-shell">
    <header className="manager-hero">
      <div><small>OPENREVO · {__APP_VERSION__}</small><h1>恢复中心</h1><p>标准权限 · 只读</p></div>
    </header>
    <main className="manager-content manager-stack">
      <section className="resource-panel">
        <h2>已有会话占用启动入口</h2>
        <p>{session?.recovery ?? '正在获取启动诊断。'}</p>
        <p>先尝试从 OpenRevo 托盘菜单退出原会话。原会话无响应时，按 Ctrl+Shift+Esc 打开任务管理器，在「详细信息」中按上面的 PID 结束原进程，再关闭本页重开 OpenRevo。</p>
        <p>此页不终止进程，不加载驱动，不修改保活或维护设置。</p>
      </section>
      <section className="resource-panel">
        <div className="resource-line"><h2>系统即时状态</h2>
          <button type="button" className="toggle-btn" disabled={loading} onClick={() => setRefresh(n => n + 1)}>刷新读数</button>
        </div>
        {loading && <p role="status">正在读取 Windows 状态…</p>}
        {error && <p className="manager-error" role="alert">{error}</p>}
        {health?.memory && <p>内存使用率 {health.memory.load}% · 可用 {gib(health.memory.available)} / {gib(health.memory.visible)}</p>}
        <ul className="manager-volumes">{health?.volumes.map(volume =>
          <li key={volume.root}><span>{volume.root}</span><b>{gib(volume.free)} 可用 / {gib(volume.total)}</b></li>
        )}</ul>
      </section>
    </main>
  </div>;
}
