import { useCallback, useEffect, useState } from 'react';
import { api, qs } from '../api/client';
import { useApp } from '../app/context';
import { Card, Empty, ErrorBox, PageHeader, Table } from '../components/ui';
import { formatBytes } from '../lib/format';
import { confirmDialog } from '../components/confirm';

interface ServiceInfo { unit: string; load_state: string; active_state: string; sub_state: string; description: string }
interface ProcessInfo { pid: number; ppid: number; name: string; user?: string | null; state: string; cpu_pct: number; mem_rss_bytes: number }

export function ServicesPage() {
  const { t } = useApp();
  const [services, setServices] = useState<ServiceInfo[]>([]);
  const [processes, setProcesses] = useState<ProcessInfo[]>([]);
  const [logs, setLogs] = useState<{ unit: string; text: string } | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [message, setMessage] = useState('');

  const loadServices = useCallback(async () => {
    try {
      const data = await api<{ items: ServiceInfo[] }>('/hosts/local/services');
      setServices(data.items);
      setError(null);
    } catch (err) { setError(err); }
  }, []);

  const loadProcesses = useCallback(async () => {
    try {
      const data = await api<{ items: ProcessInfo[] }>(`/hosts/local/processes${qs({ limit: 100, sort: 'cpu' })}`);
      setProcesses(data.items);
    } catch (err) { setError(err); }
  }, []);

  useEffect(() => { void loadServices(); void loadProcesses(); }, [loadServices, loadProcesses]);

  async function serviceAction(unit: string, action: string) {
    setError(null);
    try {
      await api(`/hosts/local/services/${encodeURIComponent(unit)}/action`, { method: 'POST', body: JSON.stringify({ action }) });
      setMessage(`${action} ${unit} ✓`);
      setTimeout(() => void loadServices(), 1200);
    } catch (err) { setError(err); }
  }

  async function showLogs(unit: string) {
    try {
      const data = await api<{ unit: string; text: string }>(`/hosts/local/services/${encodeURIComponent(unit)}/logs${qs({ lines: 200 })}`);
      setLogs(data);
    } catch (err) { setError(err); }
  }

  async function killProcess(pid: number) {
    if (!(await confirmDialog({ message: `Kill process ${pid}?`, danger: true }))) return;
    try {
      await api(`/hosts/local/processes/${pid}/kill`, { method: 'POST', body: JSON.stringify({ signal: 'TERM', confirm: true }) });
      void loadProcesses();
    } catch (err) { setError(err); }
  }

  return (
    <>
      <PageHeader
        title={t('services.title')}
        actions={<button className="btn" onClick={() => { void loadServices(); void loadProcesses(); }}>{t('common.refresh')}</button>}
      />
      <ErrorBox error={error} />
      {message && <div className="alert alert-ok">{message}</div>}
      <Card title={t('services.services')}>
        <Table head={['Unit', 'Load', 'Active', 'Sub', 'Description', '']}>
          {services.length === 0 && <tr><td colSpan={6}><Empty /></td></tr>}
          {services.map((s) => (
            <tr key={s.unit}>
              <td className="mono">{s.unit}</td>
              <td>{s.load_state}</td>
              <td>{s.active_state}</td>
              <td>{s.sub_state}</td>
              <td>{s.description}</td>
              <td className="row-actions">
                <button className="btn btn-sm" onClick={() => void serviceAction(s.unit, 'start')}>start</button>
                <button className="btn btn-sm" onClick={() => void serviceAction(s.unit, 'restart')}>restart</button>
                <button className="btn btn-sm" onClick={() => void serviceAction(s.unit, 'stop')}>stop</button>
                <button className="btn btn-sm" onClick={() => void showLogs(s.unit)}>{t('services.logs')}</button>
              </td>
            </tr>
          ))}
        </Table>
      </Card>
      {logs && (
        <Card title={`${t('services.logs')}: ${logs.unit}`} actions={<button className="btn btn-sm" onClick={() => setLogs(null)}>{t('common.cancel')}</button>}>
          <pre className="log-view">{logs.text || '(empty)'}</pre>
        </Card>
      )}
      <Card title={t('services.processes')}>
        <Table head={['PID', 'Name', 'User', 'State', 'CPU %', 'RSS', '']}>
          {processes.map((p) => (
            <tr key={p.pid}>
              <td className="mono">{p.pid}</td>
              <td>{p.name}</td>
              <td>{p.user || '-'}</td>
              <td>{p.state}</td>
              <td>{p.cpu_pct.toFixed(1)}</td>
              <td>{formatBytes(p.mem_rss_bytes)}</td>
              <td><button className="btn btn-sm btn-danger" onClick={() => void killProcess(p.pid)}>kill</button></td>
            </tr>
          ))}
        </Table>
      </Card>
    </>
  );
}
