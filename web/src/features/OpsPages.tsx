import { useCallback, useEffect, useState, type FormEvent } from 'react';
import { api, apiUrl, qs, refreshCsrf } from '../api/client';
import { useApp } from '../app/context';
import { Card, Empty, ErrorBox, PageHeader, Table } from '../components/ui';
import { formatTs } from '../lib/format';

interface Job { id: string; host_id: string; kind: string; target_type?: string | null; target_id?: string | null; status: string; progress?: number | null; message?: string | null; error?: unknown; result?: unknown; created_at: number; finished_at?: number | null }
interface JobLog { seq: number; ts: number; stream: string; line: string }

export function JobsPage() {
  const { t } = useApp();
  const [jobs, setJobs] = useState<Job[]>([]);
  const [selected, setSelected] = useState<Job | null>(null);
  const [logs, setLogs] = useState<JobLog[]>([]);
  const [error, setError] = useState<unknown>(null);

  const load = useCallback(async () => {
    try { setJobs((await api<{ items: Job[] }>('/jobs')).items); setError(null); } catch (err) { setError(err); }
  }, []);
  useEffect(() => {
    void load();
    const timer = window.setInterval(() => void load(), 5000);
    return () => window.clearInterval(timer);
  }, [load]);

  async function open(job: Job) {
    setSelected(job);
    try {
      const data = await api<{ items: JobLog[] }>(`/jobs/${job.id}/logs${qs({ limit: 500 })}`);
      setLogs(data.items);
      const fresh = await api<Job>(`/jobs/${job.id}`);
      setSelected(fresh);
    } catch (err) { setError(err); }
  }

  async function cancel(job: Job) {
    if (!window.confirm(t('jobs.cancelConfirm'))) return;
    setError(null);
    try {
      await api(`/jobs/${job.id}/cancel`, { method: 'POST' });
      void load();
    } catch (err) { setError(err); }
  }

  return (
    <>
      <PageHeader title={t('jobs.title')} actions={<button className="btn" onClick={() => void load()}>{t('common.refresh')}</button>} />
      <ErrorBox error={error} />
      <Card>
        <Table head={[t('jobs.kind'), 'Target', t('common.status'), t('jobs.progress'), 'Host', t('common.time'), '']}>
          {jobs.length === 0 && <tr><td colSpan={7}><Empty /></td></tr>}
          {jobs.map((j) => (
            <tr key={j.id} className={selected?.id === j.id ? 'row-selected' : ''}>
              <td className="mono">{j.kind}</td>
              <td>{j.target_type ? `${j.target_type}:${j.target_id ?? ''}` : '-'}</td>
              <td>{j.status}</td>
              <td>{j.progress ?? 0}%</td>
              <td>{j.host_id}</td>
              <td>{formatTs(j.created_at)}</td>
              <td className="row-actions">
                <button className="btn btn-sm" onClick={() => void open(j)}>{t('common.detail')}</button>
                {['queued', 'running', 'reconciling', 'cancelling'].includes(j.status) && (
                  <button className="btn btn-sm btn-danger" onClick={() => void cancel(j)} disabled={j.status === 'cancelling'}>
                    {t('jobs.cancel')}
                  </button>
                )}
              </td>
            </tr>
          ))}
        </Table>
      </Card>
      {selected && (
        <Card title={`${t('common.detail')} · ${selected.id}`} actions={<button className="btn btn-sm" onClick={() => setSelected(null)}>{t('common.cancel')}</button>}>
          <div className="kv">
            <span>{t('common.status')}</span><strong>{selected.status}</strong>
            <span>Message</span><strong>{selected.message || '-'}</strong>
            <span>Result</span><strong className="mono">{JSON.stringify(selected.result ?? null)}</strong>
            <span>Error</span><strong className="mono">{JSON.stringify(selected.error ?? null)}</strong>
          </div>
          <h3>{t('jobs.logs')}</h3>
          <pre className="log-view">{logs.map((l) => `[${l.stream}] ${l.line}`).join('\n') || '(no logs)'}</pre>
        </Card>
      )}
    </>
  );
}

interface AuditRow { id: string; ts: number; host_id?: string | null; actor_name: string; action: string; resource_type?: string | null; resource_id?: string | null; result: string; error_code?: string | null; source_ip?: string | null }

export function AuditPage() {
  const { t } = useApp();
  const [rows, setRows] = useState<AuditRow[]>([]);
  const [action, setAction] = useState('');
  const [error, setError] = useState<unknown>(null);

  const load = useCallback(async (act = '') => {
    try {
      const data = await api<{ items: AuditRow[] }>(`/audit-logs${qs({ limit: 200, action: act })}`);
      setRows(data.items);
      setError(null);
    } catch (err) { setError(err); }
  }, []);
  useEffect(() => { void load(); }, [load]);

  async function exportAudit(format: 'csv' | 'ndjson') {
    setError(null);
    try {
      const csrf = await refreshCsrf();
      const resp = await fetch(apiUrl('/audit-logs/export'), {
        method: 'POST',
        credentials: 'include',
        headers: { 'Content-Type': 'application/json', 'X-Rspanel-CSRF': csrf },
        body: JSON.stringify({ format, action: action || undefined, limit: 10000 }),
      });
      if (!resp.ok) throw new Error(`export failed: HTTP ${resp.status}`);
      const blob = await resp.blob();
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `rspanel-audit-${Date.now()}.${format === 'csv' ? 'csv' : 'ndjson'}`;
      a.click();
      URL.revokeObjectURL(url);
    } catch (err) {
      setError(err);
    }
  }

  return (
    <>
      <PageHeader title={t('audit.title')} actions={
        <div className="inline-form">
          <input placeholder={t('audit.action')} value={action} onChange={(e) => setAction(e.target.value)} />
          <button className="btn" onClick={() => void load(action)}>{t('common.search')}</button>
          <button className="btn" onClick={() => void exportAudit('csv')}>{t('audit.exportCsv')}</button>
          <button className="btn" onClick={() => void exportAudit('ndjson')}>{t('audit.exportNdjson')}</button>
        </div>
      } />
      <ErrorBox error={error} />
      <Card>
        <Table head={[t('common.time'), t('audit.actor'), t('audit.action'), 'Resource', t('audit.result'), 'IP', 'Host']}>
          {rows.length === 0 && <tr><td colSpan={7}><Empty /></td></tr>}
          {rows.map((r) => (
            <tr key={r.id}>
              <td>{formatTs(r.ts)}</td><td>{r.actor_name}</td><td className="mono">{r.action}</td>
              <td>{r.resource_type ? `${r.resource_type}:${r.resource_id ?? ''}` : '-'}</td>
              <td>{r.result}{r.error_code ? ` (${r.error_code})` : ''}</td>
              <td>{r.source_ip || '-'}</td><td>{r.host_id || '-'}</td>
            </tr>
          ))}
        </Table>
      </Card>
    </>
  );
}

interface AlertRule { id: string; name: string; kind: string; severity: string; cooldown_secs: number; enabled: boolean; target: unknown }
interface AlertChannel { id: string; name: string; kind: string; enabled: boolean }
interface AlertEvent { id: string; rule_id: string; host_id: string; severity: string; status: string; title: string; summary?: string | null; started_at: number }

export function AlertsPage() {
  const { t } = useApp();
  const [rules, setRules] = useState<AlertRule[]>([]);
  const [channels, setChannels] = useState<AlertChannel[]>([]);
  const [events, setEvents] = useState<AlertEvent[]>([]);
  const [error, setError] = useState<unknown>(null);
  const [rule, setRule] = useState({ name: '', severity: 'warning', metric: 'cpu.usage_pct', operator: '>', threshold: 90 });
  const [channel, setChannel] = useState({ name: '', kind: 'webhook', url: '' });

  const load = useCallback(async () => {
    try {
      const [r, c, e] = await Promise.all([
        api<{ items: AlertRule[] }>('/alert-rules'),
        api<{ items: AlertChannel[] }>('/alert-channels'),
        api<{ items: AlertEvent[] }>('/alert-events'),
      ]);
      setRules(r.items); setChannels(c.items); setEvents(e.items); setError(null);
    } catch (err) { setError(err); }
  }, []);
  useEffect(() => { void load(); }, [load]);

  async function createRule(e: FormEvent) {
    e.preventDefault(); setError(null);
    try {
      await api('/alert-rules', {
        method: 'POST',
        body: JSON.stringify({
          name: rule.name, kind: 'metric_threshold', severity: rule.severity,
          host_selector: { type: 'host', id: 'local' },
          target: { metric: rule.metric, operator: rule.operator, threshold: Number(rule.threshold) },
          channel_ids: [], cooldown_secs: 300,
        }),
      });
      setRule({ ...rule, name: '' });
      void load();
    } catch (err) { setError(err); }
  }

  async function createChannel(e: FormEvent) {
    e.preventDefault(); setError(null);
    try {
      await api('/alert-channels', {
        method: 'POST',
        body: JSON.stringify({ name: channel.name, kind: channel.kind, config: channel.kind === 'webhook' ? { url: channel.url } : {}, enabled: true }),
      });
      setChannel({ ...channel, name: '', url: '' });
      void load();
    } catch (err) { setError(err); }
  }

  return (
    <>
      <PageHeader title={t('alerts.title')} actions={<button className="btn" onClick={() => void load()}>{t('common.refresh')}</button>} />
      <ErrorBox error={error} />
      <Card title={t('alerts.rules')}>
        <form className="inline-form" onSubmit={createRule}>
          <input placeholder={t('common.name')} value={rule.name} onChange={(e) => setRule({ ...rule, name: e.target.value })} required />
          <select value={rule.severity} onChange={(e) => setRule({ ...rule, severity: e.target.value })}>
            <option value="info">info</option><option value="warning">warning</option><option value="critical">critical</option>
          </select>
          <input placeholder="metric" value={rule.metric} onChange={(e) => setRule({ ...rule, metric: e.target.value })} />
          <select value={rule.operator} onChange={(e) => setRule({ ...rule, operator: e.target.value })}>
            <option value=">">&gt;</option><option value=">=">&gt;=</option><option value="<">&lt;</option><option value="<=">&lt;=</option>
          </select>
          <input type="number" value={rule.threshold} onChange={(e) => setRule({ ...rule, threshold: Number(e.target.value) })} />
          <button className="btn btn-primary">{t('alerts.createRule')}</button>
        </form>
        <Table head={[t('common.name'), 'Kind', 'Severity', 'Target', 'Cooldown', 'Enabled']}>
          {rules.length === 0 && <tr><td colSpan={6}><Empty /></td></tr>}
          {rules.map((r) => (
            <tr key={r.id}><td>{r.name}</td><td>{r.kind}</td><td>{r.severity}</td><td className="mono">{JSON.stringify(r.target)}</td><td>{r.cooldown_secs}s</td><td>{r.enabled ? 'yes' : 'no'}</td></tr>
          ))}
        </Table>
      </Card>
      <Card title={t('alerts.channels')}>
        <form className="inline-form" onSubmit={createChannel}>
          <input placeholder={t('common.name')} value={channel.name} onChange={(e) => setChannel({ ...channel, name: e.target.value })} required />
          <select value={channel.kind} onChange={(e) => setChannel({ ...channel, kind: e.target.value })}>
            <option value="webhook">webhook</option><option value="smtp">smtp</option>
          </select>
          {channel.kind === 'webhook' && <input placeholder="https://..." value={channel.url} onChange={(e) => setChannel({ ...channel, url: e.target.value })} />}
          <button className="btn btn-primary">{t('alerts.createChannel')}</button>
        </form>
        <Table head={[t('common.name'), 'Kind', 'Enabled']}>
          {channels.length === 0 && <tr><td colSpan={3}><Empty /></td></tr>}
          {channels.map((c) => <tr key={c.id}><td>{c.name}</td><td>{c.kind}</td><td>{c.enabled ? 'yes' : 'no'}</td></tr>)}
        </Table>
      </Card>
      <Card title={t('alerts.events')}>
        <Table head={['Title', 'Severity', 'Status', 'Host', t('common.time')]}>
          {events.length === 0 && <tr><td colSpan={5}><Empty /></td></tr>}
          {events.map((ev) => <tr key={ev.id}><td>{ev.title}</td><td>{ev.severity}</td><td>{ev.status}</td><td>{ev.host_id}</td><td>{formatTs(ev.started_at)}</td></tr>)}
        </Table>
      </Card>
    </>
  );
}

interface Plugin { id: string; name: string; version: string; status: string; signature_status: string; permissions: string[]; installed_at: number }

export function PluginsPage() {
  const { t } = useApp();
  const [plugins, setPlugins] = useState<Plugin[]>([]);
  const [error, setError] = useState<unknown>(null);
  const [ticket, setTicket] = useState('');

  const load = useCallback(async () => {
    try { setPlugins((await api<{ items: Plugin[] }>('/plugins')).items); setError(null); } catch (err) { setError(err); }
  }, []);
  useEffect(() => { void load(); }, [load]);

  async function getTicket(id: string) {
    setError(null);
    try {
      const res = await api<{ ticket: string; expires_at: number }>(`/plugins/${id}/ui-ticket`, { method: 'POST' });
      setTicket(res.ticket);
    } catch (err) { setError(err); }
  }

  return (
    <>
      <PageHeader title={t('plugins.title')} actions={<button className="btn" onClick={() => void load()}>{t('common.refresh')}</button>} />
      <div className="alert alert-info">{t('plugins.manifestOnly')}</div>
      <ErrorBox error={error} />
      <Card>
        <Table head={[t('common.name'), 'Version', 'Status', 'Signature', 'Permissions', t('common.time'), '']}>
          {plugins.length === 0 && <tr><td colSpan={7}><Empty /></td></tr>}
          {plugins.map((p) => (
            <tr key={p.id}>
              <td>{p.name}<div className="muted mono">{p.id}</div></td><td>{p.version}</td><td>{p.status}</td>
              <td>{p.signature_status}</td><td className="mono">{p.permissions.join(', ')}</td><td>{formatTs(p.installed_at)}</td>
              <td><button className="btn btn-sm" onClick={() => void getTicket(p.id)}>UI ticket</button></td>
            </tr>
          ))}
        </Table>
        {ticket && <div className="muted mono">ticket: {ticket}</div>}
      </Card>
    </>
  );
}
