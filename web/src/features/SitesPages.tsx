import { useCallback, useEffect, useState, type FormEvent } from 'react';
import { api } from '../api/client';
import { useApp } from '../app/context';
import { Card, Empty, ErrorBox, PageHeader, Table } from '../components/ui';
import { InstallComponentButton } from '../components/InstallComponentButton';

interface SiteDto {
  id: string; host_id: string; name: string; kind: string; domains: string[];
  listen_port?: number | null; root_path?: string | null; upstream?: string | null;
  ssl_enabled: boolean; status: string; last_error?: string | null; created_at: number;
}

export function SitesPage() {
  const { t } = useApp();
  const [sites, setSites] = useState<SiteDto[]>([]);
  const [error, setError] = useState<unknown>(null);
  const [message, setMessage] = useState('');
  const [webServer, setWebServer] = useState<{ installed: boolean; running: boolean; version?: string | null } | null>(null);
  const [form, setForm] = useState({ name: '', kind: 'static', domains: '', listen_port: 80, root_path: '/var/www/html', upstream: '', ssl_enabled: false });

  const load = useCallback(async () => {
    try {
      const data = await api<{ items: SiteDto[] }>('/sites');
      setSites(data.items);
      setError(null);
    } catch (err) { setError(err); }
  }, []);

  const loadComponents = useCallback(async () => {
    try {
      const data = await api<{ items: Array<{ id: string; installed: boolean; running: boolean; version?: string | null }> }>('/hosts/local/components');
      setWebServer(data.items.find((i) => i.id === 'nginx') ?? null);
    } catch {
      setWebServer(null);
    }
  }, []);

  useEffect(() => { void load(); void loadComponents(); }, [load, loadComponents]);

  async function create(e: FormEvent) {
    e.preventDefault();
    setError(null);
    setMessage('');
    try {
      const body = {
        host_id: 'local', name: form.name, kind: form.kind,
        domains: form.domains.split(',').map((d) => d.trim()).filter(Boolean),
        listen_port: Number(form.listen_port),
        root_path: form.root_path || null, upstream: form.upstream || null, ssl_enabled: form.ssl_enabled,
      };
      await api('/sites', { method: 'POST', body: JSON.stringify(body) });
      setMessage(t('common.success'));
      setForm({ ...form, name: '', domains: '', upstream: '' });
      void load();
    } catch (err) { setError(err); }
  }

  async function remove(id: string) {
    if (!window.confirm(`Delete site ${id}?`)) return;
    try {
      await api(`/sites/${id}`, { method: 'DELETE' });
      void load();
    } catch (err) { setError(err); }
  }

  return (
    <>
      <PageHeader title={t('sites.title')} actions={<button className="btn" onClick={() => void load()}>{t('common.refresh')}</button>} />
      <ErrorBox error={error} />
      {message && <div className="alert alert-ok">{message}</div>}
      {webServer && (!webServer.installed || !webServer.running) && (
        <div className="alert alert-warn">
          <p>{t('components.nginxMissing')}</p>
          <InstallComponentButton component="nginx" label={t('components.installNginx')} onInstalled={() => void loadComponents()} />
        </div>
      )}
      <Card title={t('sites.create')}>
        <form className="form-grid" onSubmit={create}>
          <label>{t('common.name')}<input value={form.name} onChange={(e) => setForm({ ...form, name: e.target.value })} required /></label>
          <label>{t('sites.kind')}
            <select value={form.kind} onChange={(e) => setForm({ ...form, kind: e.target.value })}>
              <option value="static">static</option>
              <option value="proxy">reverse_proxy</option>
            </select>
          </label>
          <label>{t('sites.domains')}<input placeholder="example.com, www.example.com" value={form.domains} onChange={(e) => setForm({ ...form, domains: e.target.value })} required /></label>
          <label>{t('sites.listeningPort')}<input type="number" value={form.listen_port} onChange={(e) => setForm({ ...form, listen_port: Number(e.target.value) })} /></label>
          <label>{t('sites.rootPath')}<input value={form.root_path} onChange={(e) => setForm({ ...form, root_path: e.target.value })} /></label>
          <label>{t('sites.upstream')}<input placeholder="http://127.0.0.1:3000" value={form.upstream} onChange={(e) => setForm({ ...form, upstream: e.target.value })} /></label>
          <label className="checkbox"><input type="checkbox" checked={form.ssl_enabled} onChange={(e) => setForm({ ...form, ssl_enabled: e.target.checked })} /> {t('sites.ssl')}</label>
          <div><button className="btn btn-primary" disabled={!webServer?.installed || !webServer?.running}>{t('sites.create')}</button></div>
        </form>
      </Card>
      <Card>
        <Table head={[t('common.name'), t('sites.kind'), t('sites.domains'), 'Port', t('sites.upstream'), t('common.status'), '']}>
          {sites.length === 0 && <tr><td colSpan={7}><Empty /></td></tr>}
          {sites.map((s) => (
            <tr key={s.id}>
              <td>{s.name}</td><td>{s.kind}</td><td>{s.domains.join(', ')}</td><td>{s.listen_port ?? '-'}</td>
              <td>{s.upstream || s.root_path || '-'}</td><td>{s.status}{s.last_error ? ` (${s.last_error})` : ''}</td>
              <td><button className="btn btn-sm btn-danger" onClick={() => void remove(s.id)}>{t('common.delete')}</button></td>
            </tr>
          ))}
        </Table>
      </Card>
    </>
  );
}

export function CertificatesPage() {
  const { t } = useApp();
  return (
    <>
      <PageHeader title={t('certificates.title')} />
      <Card><p>{t('certificates.desc')}</p></Card>
    </>
  );
}
