import { useCallback, useEffect, useState } from 'react';
import { api } from '../api/client';
import { useApp } from '../app/context';
import { Card, ErrorBox, Loading, PageHeader, Table } from '../components/ui';
import { formatBytes, formatDuration, formatTs } from '../lib/format';

interface Overview {
  host_id: string;
  hostname: string;
  os: string;
  kernel: string;
  arch: string;
  uptime_secs: number;
  cpu_count: number;
  cpu_model: string;
  cpu_usage_pct: number;
  load: { one: number; five: number; fifteen: number };
  mem_total_bytes: number;
  mem_used_bytes: number;
  mem_available_bytes: number;
  swap_total_bytes: number;
  swap_used_bytes: number;
  disks: Array<{ mount: string; device: string; fs_type: string; total_bytes: number; used_bytes: number; available_bytes: number; usage_pct: number }>;
  networks: Array<{ name: string; rx_bytes_total: number; tx_bytes_total: number; rx_rate_bps: number; tx_rate_bps: number; is_up: boolean }>;
  process_count: number;
  timestamp_ms: number;
}

interface Health { host_id: string; status: string; agent_version?: string; protocol_version?: string; boot_id?: string }

export function DashboardPage() {
  const { t } = useApp();
  const [data, setData] = useState<Overview | null>(null);
  const [health, setHealth] = useState<Health | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [loading, setLoading] = useState(true);

  const load = useCallback(async () => {
    try {
      const [ov, h] = await Promise.all([
        api<Overview>('/hosts/local/overview'),
        api<Health>('/hosts/local/health').catch(() => null),
      ]);
      setData(ov);
      setHealth(h);
      setError(null);
    } catch (err) {
      setError(err);
      api<Health>('/hosts/local/health').then(setHealth).catch(() => undefined);
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
    const timer = window.setInterval(() => void load(), 5000);
    return () => window.clearInterval(timer);
  }, [load]);

  const memPct = data ? (data.mem_used_bytes / Math.max(1, data.mem_total_bytes)) * 100 : 0;

  return (
    <>
      <PageHeader
        title={t('dashboard.title')}
        actions={<button className="btn" onClick={() => void load()}>{t('common.refresh')}</button>}
      />
      {loading && <Loading />}
      <ErrorBox error={error} />
      {health && (
        <div className={`alert ${health.status === 'online' ? 'alert-ok' : 'alert-warn'}`}>
          {health.status === 'online' ? t('dashboard.agentOnline') : t('dashboard.agentOffline')}
          {health.agent_version && <> · v{health.agent_version}</>}
          {health.protocol_version && <> · protocol {health.protocol_version}</>}
        </div>
      )}
      {data && (
        <>
          <div className="stat-grid">
            <div className="stat">
              <div className="stat-label">{t('dashboard.cpu')}</div>
              <div className="stat-value">{data.cpu_usage_pct.toFixed(1)}%</div>
              <div className="muted">{data.cpu_count} cores · {data.cpu_model}</div>
            </div>
            <div className="stat">
              <div className="stat-label">{t('dashboard.mem')}</div>
              <div className="stat-value">{memPct.toFixed(1)}%</div>
              <div className="progress"><div style={{ width: `${Math.min(100, memPct)}%` }} /></div>
              <div className="muted">{formatBytes(data.mem_used_bytes)} / {formatBytes(data.mem_total_bytes)}</div>
            </div>
            <div className="stat">
              <div className="stat-label">{t('dashboard.load')}</div>
              <div className="stat-value">{data.load.one.toFixed(2)}</div>
              <div className="muted">5m {data.load.five.toFixed(2)} · 15m {data.load.fifteen.toFixed(2)}</div>
            </div>
            <div className="stat">
              <div className="stat-label">{t('dashboard.uptime')}</div>
              <div className="stat-value small">{formatDuration(data.uptime_secs)}</div>
              <div className="muted">{data.process_count} processes · {formatTs(data.timestamp_ms)}</div>
            </div>
          </div>
          <Card title={t('common.host')}>
            <div className="kv">
              <span>{t('dashboard.host')}</span><strong>{data.hostname}</strong>
              <span>{t('dashboard.os')}</span><strong>{data.os}</strong>
              <span>{t('dashboard.kernel')}</span><strong>{data.kernel}</strong>
              <span>Arch</span><strong>{data.arch}</strong>
              <span>Swap</span><strong>{formatBytes(data.swap_used_bytes)} / {formatBytes(data.swap_total_bytes)}</strong>
            </div>
          </Card>
          <Card title={t('dashboard.disks')}>
            <Table head={['Mount', 'Device', 'FS', 'Used / Total', 'Usage']}>
              {data.disks.map((d) => (
                <tr key={d.mount}>
                  <td>{d.mount}</td>
                  <td>{d.device}</td>
                  <td>{d.fs_type}</td>
                  <td>{formatBytes(d.used_bytes)} / {formatBytes(d.total_bytes)}</td>
                  <td>
                    <div className="progress inline"><div style={{ width: `${Math.min(100, d.usage_pct)}%` }} /></div>
                    <span>{d.usage_pct.toFixed(1)}%</span>
                  </td>
                </tr>
              ))}
            </Table>
          </Card>
          <Card title={t('dashboard.networks')}>
            <Table head={['Interface', 'State', 'RX', 'TX', 'RX/s', 'TX/s']}>
              {data.networks.map((n) => (
                <tr key={n.name}>
                  <td>{n.name}</td>
                  <td>{n.is_up ? 'up' : 'down'}</td>
                  <td>{formatBytes(n.rx_bytes_total)}</td>
                  <td>{formatBytes(n.tx_bytes_total)}</td>
                  <td>{formatBytes(n.rx_rate_bps)}/s</td>
                  <td>{formatBytes(n.tx_rate_bps)}/s</td>
                </tr>
              ))}
            </Table>
          </Card>
        </>
      )}
    </>
  );
}
