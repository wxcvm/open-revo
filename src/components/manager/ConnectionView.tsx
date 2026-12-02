import { useEffect, useRef, useState } from 'react';
import { Network } from 'lucide-react';
import { dateTime, manager, textError } from './api';
import type { Connection } from './api';

const connectivity: Record<string, string> = {
  Internet: 'Windows 报告可联网', LocalNetwork: 'Windows 报告仅本地网络',
  Subnet: 'Windows 报告仅子网', NoTraffic: 'Windows 未检测到通信',
};
const flag = (value: boolean | null) => value == null ? '未取得' : value ? '已配置' : '未配置';

export function ConnectionView({ showStandby }: { showStandby: () => void }) {
  const [report, setReport] = useState<Connection>();
  const [running, setRunning] = useState(false);
  const [error, setError] = useState('');
  const pending = useRef(false);
  const active = useRef(false);

  useEffect(() => { active.current = true; return () => { active.current = false; }; }, []);
  const run = async () => {
    if (pending.current) return;
    pending.current = true;
    setRunning(true); setError('');
    try {
      const data = await manager.connection();
      if (active.current) setReport(data);
    } catch (cause) {
      if (active.current) setError(textError(cause));
    } finally {
      pending.current = false;
      if (active.current) setRunning(false);
    }
  };

  return <div className="manager-stack">
    <section className="resource-panel">
      <div className="resource-line"><h3><Network size={18} /> 本机连接诊断</h3><div className="resource-actions">
        <button type="button" className="toggle-btn active-indigo" disabled={running}
          onClick={() => void run()}>{report ? '刷新网络读数' : '读取本机网络'}</button>
        <button type="button" className="toggle-btn" onClick={showStandby}>检查待机断连记录</button>
      </div></div>
      <p>读取 Windows 的连接状态、活动路由、DNS 和当前用户代理配置。不主动访问外网，不修改代理、DNS、网卡或 TUN。</p>
      {running && <p role="status">正在读取 Windows 网络配置…</p>}
      {error && <p role="alert" className="manager-error">{error}{report && ' · 以下保留上一次读数。'}</p>}
      {report && <>
        <p>采样时间：{dateTime(report.captured_ms)}。这是本机读数，不证明 Harness 或任一目标站点可达。</p>
        <div className="manager-data-pills">
          <span>当前用户手动代理登记 <b>{flag(report.proxy_manual)}</b></span>
          <span>当前用户 PAC 登记 <b>{flag(report.proxy_pac)}</b></span>
          <span>IPv4 / IPv6 默认及半网段路由 <b>{report.routes_read ? report.route_total : '未取得'}</b></span>
        </div>
        <p>代理栏只显示当前用户的 Windows 登记，不判定组策略、WinHTTP 或应用自己的代理。</p>
        {!!report.split_default.length && <p>
          {report.split_default.map(layer => layer.interface + '（IPv' + layer.family + '）').join('、')}
          {' '}存在两条同接口 /1 路由，覆盖对应地址族的默认路由范围；这不等于已识别某个代理或 VPN。
        </p>}
        {!!report.warnings.length && <details className="manager-warnings"><summary>部分数据未取得</summary>
          <ul>{report.warnings.map((warning, i) => <li key={i}>{warning}</li>)}</ul></details>}
      </>}
    </section>
    {report && <>
      <section className="resource-panel">
        <h3>Windows 连接状态</h3>
        {!report.profiles_read ? <p>连接状态未取得。</p> : !report.profiles.length ? <p>Windows 没有返回连接配置。</p> :
          <div className="resource-table-wrap"><table className="resource-table manager-table">
            <thead><tr><th scope="col">接口</th><th scope="col">IPv4</th><th scope="col">IPv6</th></tr></thead>
            <tbody>{report.profiles.map(row => <tr key={row.index}>
              <td>{row.interface} <small>#{row.index}</small></td>
              <td>{connectivity[row.ipv4] || row.ipv4 || '未取得'}</td>
              <td>{connectivity[row.ipv6] || row.ipv6 || '未取得'}</td>
            </tr>)}</tbody>
          </table></div>}
      </section>
      <section className="resource-panel">
        <h3>活动路由与 DNS</h3>
        <p>仅展示 IPv4 / IPv6 默认路由和常见 /1 路由。目标先按最长前缀匹配；同前缀的合计跃点数可辅助比较，不据此推断某应用实际走的链路。</p>
        {!report.routes_read ? <p>活动路由未取得。</p> : !report.routes.length ? <p>未读到上述前缀的活动路由。</p> :
          <div className="resource-table-wrap"><table className="resource-table manager-table">
            <thead><tr><th scope="col">目标前缀</th><th scope="col">出口接口</th><th scope="col">下一跳</th><th scope="col">跃点数</th></tr></thead>
            <tbody>{report.routes.map((row, i) => <tr key={row.index + '/' + row.prefix + '/' + row.next_hop + '/' + i}>
              <td>{row.prefix}</td><td>{row.interface} <small>#{row.index}</small></td><td>{row.next_hop}</td>
              <td>{row.total_metric ?? '未取得'}<small>路由 {row.route_metric} + 接口 {row.interface_metric ?? '未取得'}</small></td>
            </tr>)}</tbody>
          </table></div>}
        {report.route_total > report.routes.length && <p>仅显示前 {report.routes.length} 条路由。</p>}
        <h3>相关接口的 DNS 配置</h3>
        {!report.dns_read ? <p>DNS 配置未取得。</p> : !report.dns.length ? <p>相关接口没有返回 DNS 服务器。</p> :
          <ul>{report.dns.map((row, i) => <li key={row.index + '/' + row.family + '/' + i}>
            {row.interface} · IPv{row.family}：{row.servers.join('、')}
          </li>)}</ul>}
        <p>显示的是已配置的服务器，不代表最近实际查询由它处理。</p>
      </section>
    </>}
  </div>;
}
