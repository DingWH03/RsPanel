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

interface AlertRule { id: string; name: string; kind: string; severity: string; cooldown_secs: number; enabled: boolean; target: Record<string, unknown>; channel_ids: string[]; host_selector: unknown }
interface AlertChannel { id: string; name: string; kind: string; enabled: boolean; config: Record<string, unknown>; has_password?: boolean; has_secret?: boolean }
interface AlertEvent { id: string; rule_id?: string | null; host_id?: string | null; severity: string; status: string; title: string; summary?: string; detail?: unknown; started_at: number; resolved_at?: number | null; last_notified_at?: number | null; notify_count: number }
interface AlertDelivery { id: string; event_id: string; channel_id: string; status: string; attempt: number; response_code?: number | null; error_message?: string | null; created_at: number }
interface AlertEventDetail { event: AlertEvent; deliveries: AlertDelivery[] }

export function AlertsPage() {
  const { t } = useApp();
  const [rules, setRules] = useState<AlertRule[]>([]);
  const [channels, setChannels] = useState<AlertChannel[]>([]);
  const [events, setEvents] = useState<AlertEvent[]>([]);
  const [error, setError] = useState<unknown>(null);
  const [statusFilter, setStatusFilter] = useState('');
  const [severityFilter, setSeverityFilter] = useState('');
  const [detail, setDetail] = useState<AlertEventDetail | null>(null);
  const [testResult, setTestResult] = useState('');
  const [rule, setRule] = useState({
    name: '', severity: 'warning', kind: 'metric_threshold', metric: 'cpu.usage_pct',
    operator: '>', threshold: 90, durationSecs: 0, eventType: 'auth.login.failure',
    eventCount: 3, eventWindow: 60, daysBefore: 14, afterSecs: 30, channelIds: [] as string[], cooldown: 300,
  });
  const [channel, setChannel] = useState({
    name: '', kind: 'webhook', url: '', secret: '', allowInsecure: false,
    smtpHost: '', smtpPort: 587, smtpSecurity: 'starttls', smtpUser: '', smtpPass: '', smtpFrom: '', smtpTo: '',
  });

  const load = useCallback(async () => {
    try {
      const [r, c, e] = await Promise.all([
        api<{ items: AlertRule[] }>('/alert-rules'),
        api<{ items: AlertChannel[] }>('/alert-channels'),
        api<{ items: AlertEvent[] }>(`/alert-events${qs({ status: statusFilter, severity: severityFilter })}`),
      ]);
      setRules(r.items); setChannels(c.items); setEvents(e.items); setError(null);
    } catch (err) { setError(err); }
  }, [statusFilter, severityFilter]);
  useEffect(() => { void load(); }, [load]);
  useEffect(() => {
    const es = new EventSource(apiUrl('/events/stream?topics=alerts'));
    es.onmessage = () => { void load(); };
    return () => es.close();
  }, [load]);

  async function createRule(e: FormEvent) {
    e.preventDefault(); setError(null);
    let target: Record<string, unknown>;
    if (rule.kind === 'metric_threshold') {
      target = { metric: rule.metric, operator: rule.operator, threshold: Number(rule.threshold), duration_secs: Number(rule.durationSecs) };
    } else if (rule.kind === 'event') {
      target = { event_type: rule.eventType, count: Number(rule.eventCount), window_secs: Number(rule.eventWindow) };
    } else if (rule.kind === 'cert_expiry') {
      target = { days_before: Number(rule.daysBefore) };
    } else {
      target = { after_secs: Number(rule.afterSecs) };
    }
    try {
      await api('/alert-rules', {
        method: 'POST',
        body: JSON.stringify({
          name: rule.name, kind: rule.kind, severity: rule.severity,
          host_selector: { type: 'host', id: 'local' },
          target, channel_ids: rule.channelIds, cooldown_secs: Number(rule.cooldown),
        }),
      });
      setRule({ ...rule, name: '' });
      void load();
    } catch (err) { setError(err); }
  }

  async function patchRule(r: AlertRule, patch: Record<string, unknown>) {
    setError(null);
    try { await api(`/alert-rules/${r.id}`, { method: 'PATCH', body: JSON.stringify(patch) }); void load(); }
    catch (err) { setError(err); }
  }

  async function deleteRule(r: AlertRule) {
    if (!window.confirm(t('alerts.deleteConfirm'))) return;
    setError(null);
    try { await api(`/alert-rules/${r.id}`, { method: 'DELETE' }); void load(); }
    catch (err) { setError(err); }
  }

  async function createChannel(e: FormEvent) {
    e.preventDefault(); setError(null);
    let config: Record<string, unknown>;
    if (channel.kind === 'webhook') {
      config = { url: channel.url, ...(channel.secret ? { secret: channel.secret } : {}), ...(channel.allowInsecure ? { allow_insecure_http: true } : {}) };
    } else {
      config = {
        host: channel.smtpHost, port: Number(channel.smtpPort), security: channel.smtpSecurity,
        ...(channel.smtpUser ? { username: channel.smtpUser } : {}),
        ...(channel.smtpPass ? { password: channel.smtpPass } : {}),
        from: channel.smtpFrom, to: channel.smtpTo.split(',').map((s) => s.trim()).filter(Boolean),
      };
    }
    try {
      await api('/alert-channels', {
        method: 'POST',
        body: JSON.stringify({ name: channel.name, kind: channel.kind, config, enabled: true }),
      });
      setChannel({ ...channel, name: '', url: '', secret: '', smtpPass: '', smtpHost: '', smtpFrom: '', smtpTo: '' });
      void load();
    } catch (err) { setError(err); }
  }

  async function testChannel(c: AlertChannel) {
    setError(null); setTestResult('');
    try {
      const res = await api<{ ok: boolean; response_code?: number; error?: string }>(`/alert-channels/${c.id}/test`, { method: 'POST' });
      setTestResult(res.ok ? `${c.name}: ${t('alerts.testOk')} (${res.response_code ?? 'ok'})` : `${c.name}: ${t('alerts.testFailed')} · ${res.error ?? ''}`);
    } catch (err) { setError(err); }
  }

  async function toggleChannel(c: AlertChannel) {
    setError(null);
    try { await api(`/alert-channels/${c.id}`, { method: 'PATCH', body: JSON.stringify({ enabled: !c.enabled }) }); void load(); }
    catch (err) { setError(err); }
  }

  async function deleteChannel(c: AlertChannel) {
    if (!window.confirm(t('alerts.deleteConfirm'))) return;
    setError(null);
    try { await api(`/alert-channels/${c.id}`, { method: 'DELETE' }); void load(); }
    catch (err) { setError(err); }
  }

  async function openEvent(ev: AlertEvent) {
    setError(null);
    try { setDetail(await api<AlertEventDetail>(`/alert-events/${ev.id}`)); }
    catch (err) { setError(err); }
  }

  async function eventAction(ev: AlertEvent, action: 'ack' | 'resolve') {
    setError(null);
    try {
      const updated = await api<AlertEvent>(`/alert-events/${ev.id}/${action}`, { method: 'POST' });
      if (detail?.event.id === ev.id) setDetail({ ...detail, event: updated });
      void load();
    } catch (err) { setError(err); }
  }

  return (
    <>
      <PageHeader title={t('alerts.title')} actions={<button className="btn" onClick={() => void load()}>{t('common.refresh')}</button>} />
      <ErrorBox error={error} />
      {testResult && <div className="alert alert-info">{testResult}</div>}
      <Card title={t('alerts.rules')}>
        <form className="inline-form" onSubmit={createRule}>
          <input placeholder={t('common.name')} value={rule.name} onChange={(e) => setRule({ ...rule, name: e.target.value })} required />
          <select value={rule.kind} onChange={(e) => setRule({ ...rule, kind: e.target.value })}>
            <option value="metric_threshold">{t('alerts.kindMetric')}</option>
            <option value="event">{t('alerts.kindEvent')}</option>
            <option value="cert_expiry">{t('alerts.kindCert')}</option>
            <option value="agent_offline">{t('alerts.kindOffline')}</option>
          </select>
          <select value={rule.severity} onChange={(e) => setRule({ ...rule, severity: e.target.value })}>
            <option value="info">info</option><option value="warning">warning</option><option value="critical">critical</option>
          </select>
          {rule.kind === 'metric_threshold' && (
            <>
              <input placeholder="metric" value={rule.metric} onChange={(e) => setRule({ ...rule, metric: e.target.value })} />
              <select value={rule.operator} onChange={(e) => setRule({ ...rule, operator: e.target.value })}>
                <option value=">">&gt;</option><option value=">=">&gt;=</option><option value="<">&lt;</option><option value="<=">&lt;=</option>
              </select>
              <input type="number" step="any" value={rule.threshold} onChange={(e) => setRule({ ...rule, threshold: Number(e.target.value) })} />
              <input type="number" min="0" title="duration_secs" value={rule.durationSecs} onChange={(e) => setRule({ ...rule, durationSecs: Number(e.target.value) })} />
            </>
          )}
          {rule.kind === 'event' && (
            <>
              <input placeholder="event_type" value={rule.eventType} onChange={(e) => setRule({ ...rule, eventType: e.target.value })} />
              <input type="number" min="1" title="count" value={rule.eventCount} onChange={(e) => setRule({ ...rule, eventCount: Number(e.target.value) })} />
              <input type="number" min="1" title="window_secs" value={rule.eventWindow} onChange={(e) => setRule({ ...rule, eventWindow: Number(e.target.value) })} />
            </>
          )}
          {rule.kind === 'cert_expiry' && (
            <input type="number" min="1" title="days_before" value={rule.daysBefore} onChange={(e) => setRule({ ...rule, daysBefore: Number(e.target.value) })} />
          )}
          {rule.kind === 'agent_offline' && (
            <input type="number" min="1" title="after_secs" value={rule.afterSecs} onChange={(e) => setRule({ ...rule, afterSecs: Number(e.target.value) })} />
          )}
          <input type="number" min="0" title="cooldown_secs" value={rule.cooldown} onChange={(e) => setRule({ ...rule, cooldown: Number(e.target.value) })} />
          <button className="btn btn-primary">{t('alerts.createRule')}</button>
        </form>
        {channels.length > 0 && (
          <div className="inline-form">
            <span className="muted">{t('alerts.channels')}:</span>
            {channels.map((c) => (
              <label className="checkbox" key={c.id}>
                <input
                  type="checkbox"
                  checked={rule.channelIds.includes(c.id)}
                  onChange={(e) => setRule({
                    ...rule,
                    channelIds: e.target.checked ? [...rule.channelIds, c.id] : rule.channelIds.filter((id) => id !== c.id),
                  })}
                />
                {c.name}
              </label>
            ))}
          </div>
        )}
        <Table head={[t('common.name'), 'Kind', 'Severity', 'Target', 'Cooldown', t('common.status'), '']}>
          {rules.length === 0 && <tr><td colSpan={7}><Empty /></td></tr>}
          {rules.map((r) => (
            <tr key={r.id}>
              <td>{r.name}</td><td>{r.kind}</td><td>{r.severity}</td>
              <td className="mono">{JSON.stringify(r.target)}</td><td>{r.cooldown_secs}s</td>
              <td>{r.enabled ? 'yes' : 'no'}</td>
              <td className="row-actions">
                <button className="btn btn-sm" onClick={() => void patchRule(r, { enabled: !r.enabled })}>{r.enabled ? t('alerts.disable') : t('alerts.enable')}</button>
                <button className="btn btn-sm btn-danger" onClick={() => void deleteRule(r)}>{t('common.delete')}</button>
              </td>
            </tr>
          ))}
        </Table>
      </Card>
      <Card title={t('alerts.channels')}>
        <form className="inline-form" onSubmit={createChannel}>
          <input placeholder={t('common.name')} value={channel.name} onChange={(e) => setChannel({ ...channel, name: e.target.value })} required />
          <select value={channel.kind} onChange={(e) => setChannel({ ...channel, kind: e.target.value })}>
            <option value="webhook">webhook</option><option value="smtp">smtp</option>
          </select>
          {channel.kind === 'webhook' && (
            <>
              <input placeholder="https://..." value={channel.url} onChange={(e) => setChannel({ ...channel, url: e.target.value })} required />
              <input type="password" placeholder="HMAC secret" value={channel.secret} onChange={(e) => setChannel({ ...channel, secret: e.target.value })} />
              <label className="checkbox">
                <input type="checkbox" checked={channel.allowInsecure} onChange={(e) => setChannel({ ...channel, allowInsecure: e.target.checked })} />
                {t('alerts.allowInsecure')}
              </label>
            </>
          )}
          {channel.kind === 'smtp' && (
            <>
              <input placeholder="smtp.example.com" value={channel.smtpHost} onChange={(e) => setChannel({ ...channel, smtpHost: e.target.value })} required />
              <input type="number" placeholder="port" value={channel.smtpPort} onChange={(e) => setChannel({ ...channel, smtpPort: Number(e.target.value) })} />
              <select value={channel.smtpSecurity} onChange={(e) => setChannel({ ...channel, smtpSecurity: e.target.value })}>
                <option value="starttls">starttls</option><option value="tls">tls</option><option value="none">none</option>
              </select>
              <input placeholder="username" value={channel.smtpUser} onChange={(e) => setChannel({ ...channel, smtpUser: e.target.value })} />
              <input type="password" placeholder="password" value={channel.smtpPass} onChange={(e) => setChannel({ ...channel, smtpPass: e.target.value })} />
              <input placeholder="from@example.com" value={channel.smtpFrom} onChange={(e) => setChannel({ ...channel, smtpFrom: e.target.value })} required />
              <input placeholder="to@example.com,ops@example.com" value={channel.smtpTo} onChange={(e) => setChannel({ ...channel, smtpTo: e.target.value })} required />
            </>
          )}
          <button className="btn btn-primary">{t('alerts.createChannel')}</button>
        </form>
        <Table head={[t('common.name'), 'Kind', t('common.status'), 'Secret', '']}>
          {channels.length === 0 && <tr><td colSpan={5}><Empty /></td></tr>}
          {channels.map((c) => (
            <tr key={c.id}>
              <td>{c.name}</td><td>{c.kind}</td><td>{c.enabled ? 'yes' : 'no'}</td>
              <td>{c.has_secret ? t('alerts.hasSecret') : c.has_password ? t('alerts.hasPassword') : '-'}</td>
              <td className="row-actions">
                <button className="btn btn-sm" onClick={() => void testChannel(c)}>{t('alerts.test')}</button>
                <button className="btn btn-sm" onClick={() => void toggleChannel(c)}>{c.enabled ? t('alerts.disable') : t('alerts.enable')}</button>
                <button className="btn btn-sm btn-danger" onClick={() => void deleteChannel(c)}>{t('common.delete')}</button>
              </td>
            </tr>
          ))}
        </Table>
      </Card>
      <Card title={t('alerts.events')} actions={
        <div className="inline-form">
          <select value={statusFilter} onChange={(e) => setStatusFilter(e.target.value)}>
            <option value="">{t('alerts.allStatus')}</option>
            <option value="active">active</option><option value="acknowledged">acknowledged</option><option value="resolved">resolved</option>
          </select>
          <select value={severityFilter} onChange={(e) => setSeverityFilter(e.target.value)}>
            <option value="">{t('alerts.allSeverity')}</option>
            <option value="info">info</option><option value="warning">warning</option><option value="critical">critical</option>
          </select>
        </div>
      }>
        <Table head={['Title', 'Severity', t('common.status'), 'Host', t('common.time'), 'Notify', '']}>
          {events.length === 0 && <tr><td colSpan={7}><Empty /></td></tr>}
          {events.map((ev) => (
            <tr key={ev.id}>
              <td>{ev.title}<div className="muted small">{ev.summary}</div></td>
              <td>{ev.severity}</td><td>{ev.status}</td><td>{ev.host_id || '-'}</td>
              <td>{formatTs(ev.started_at)}</td><td>{ev.notify_count}</td>
              <td className="row-actions">
                <button className="btn btn-sm" onClick={() => void openEvent(ev)}>{t('common.detail')}</button>
                {ev.status === 'active' && <button className="btn btn-sm" onClick={() => void eventAction(ev, 'ack')}>{t('alerts.ack')}</button>}
                {ev.status !== 'resolved' && <button className="btn btn-sm" onClick={() => void eventAction(ev, 'resolve')}>{t('alerts.resolve')}</button>}
              </td>
            </tr>
          ))}
        </Table>
      </Card>
      {detail && (
        <Card title={`${t('alerts.eventDetail')} · ${detail.event.id}`} actions={<button className="btn btn-sm" onClick={() => setDetail(null)}>{t('common.cancel')}</button>}>
          <div className="kv">
            <span>{t('common.status')}</span><strong>{detail.event.status}</strong>
            <span>Summary</span><strong>{detail.event.summary}</strong>
            <span>Detail</span><strong className="mono">{JSON.stringify(detail.event.detail ?? null)}</strong>
          </div>
          <h3>{t('alerts.deliveries')}</h3>
          <Table head={['Channel', 'Attempt', t('common.status'), 'HTTP', 'Error', t('common.time')]}>
            {detail.deliveries.length === 0 && <tr><td colSpan={6}><Empty /></td></tr>}
            {detail.deliveries.map((d) => (
              <tr key={d.id}>
                <td className="mono">{d.channel_id}</td><td>{d.attempt}</td><td>{d.status}</td>
                <td>{d.response_code ?? '-'}</td><td>{d.error_message || '-'}</td><td>{formatTs(d.created_at)}</td>
              </tr>
            ))}
          </Table>
        </Card>
      )}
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
