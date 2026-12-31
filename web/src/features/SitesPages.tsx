import { useCallback, useEffect, useState, type FormEvent } from 'react';
import { api, qs } from '../api/client';
import { useApp } from '../app/context';
import { Card, Empty, ErrorBox, PageHeader, Table } from '../components/ui';
import { InstallComponentButton } from '../components/InstallComponentButton';
import { formatTs } from '../lib/format';
import { confirmDialog } from '../components/confirm';

interface SiteDto {
  id: string; host_id: string; name: string; kind: string; domains: string[];
  listen_port?: number | null; root_path?: string | null; upstream?: string | null;
  ssl_enabled: boolean; certificate_id?: string | null; options?: Record<string, unknown>;
  config_hash?: string | null; observed_hash?: string | null; drift?: boolean; desired_version?: number;
  status: string; last_error?: string | null; created_at: number; updated_at?: number;
}
interface SiteVersion { id: string; version: number; config_hash: string; action: string; created_by?: string | null; created_at: number }
interface CertificateDto {
  id: string; host_id: string; name: string; domains: string[]; source: string;
  issuer?: string | null; not_before?: number | null; not_after?: number | null;
  auto_renew: boolean; status: string; fingerprint?: string | null; has_private_key: boolean;
  created_at: number; updated_at: number;
}

interface SiteFormState {
  name: string; kind: string; domains: string; listen_port: number; root_path: string;
  upstream: string; ssl_enabled: boolean; certificate_id: string;
  client_max_body_size: string; proxy_read_timeout: string; gzip: boolean; hsts: boolean; spa_fallback: boolean;
}

const EMPTY_SITE_FORM: SiteFormState = {
  name: '', kind: 'static', domains: '', listen_port: 80, root_path: '/var/www/html',
  upstream: '', ssl_enabled: false, certificate_id: '',
  client_max_body_size: '', proxy_read_timeout: '', gzip: false, hsts: false, spa_fallback: false,
};

function buildOptions(form: SiteFormState): Record<string, unknown> {
  const options: Record<string, unknown> = {};
  if (form.client_max_body_size.trim()) options.client_max_body_size = form.client_max_body_size.trim();
  if (form.proxy_read_timeout.trim()) options.proxy_read_timeout = Number(form.proxy_read_timeout);
  if (form.gzip) options.gzip = true;
  if (form.hsts) options.hsts = true;
  if (form.spa_fallback) options.spa_fallback = true;
  return options;
}

function formFromSite(s: SiteDto): SiteFormState {
  const opts = (s.options || {}) as Record<string, unknown>;
  return {
    name: s.name,
    kind: s.kind === 'reverse_proxy' ? 'proxy' : s.kind,
    domains: s.domains.join(', '),
    listen_port: s.listen_port ?? 80,
    root_path: s.root_path ?? '',
    upstream: s.upstream ?? '',
    ssl_enabled: s.ssl_enabled,
    certificate_id: s.certificate_id ?? '',
    client_max_body_size: typeof opts.client_max_body_size === 'string' ? opts.client_max_body_size : '',
    proxy_read_timeout: opts.proxy_read_timeout !== undefined ? String(opts.proxy_read_timeout) : '',
    gzip: Boolean(opts.gzip),
    hsts: Boolean(opts.hsts),
    spa_fallback: Boolean(opts.spa_fallback),
  };
}

export function SitesPage() {
  const { t } = useApp();
  const [sites, setSites] = useState<SiteDto[]>([]);
  const [certs, setCerts] = useState<CertificateDto[]>([]);
  const [error, setError] = useState<unknown>(null);
  const [message, setMessage] = useState('');
  const [webServer, setWebServer] = useState<{ installed: boolean; running: boolean; version?: string | null } | null>(null);
  const [form, setForm] = useState<SiteFormState>(EMPTY_SITE_FORM);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editForm, setEditForm] = useState<SiteFormState>(EMPTY_SITE_FORM);
  const [versionsFor, setVersionsFor] = useState<string | null>(null);
  const [versions, setVersions] = useState<SiteVersion[]>([]);

  const load = useCallback(async () => {
    try {
      const [siteData, certData] = await Promise.all([
        api<{ items: SiteDto[] }>('/sites'),
        api<{ items: CertificateDto[] }>('/certificates'),
      ]);
      setSites(siteData.items);
      setCerts(certData.items);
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

  function payloadFromForm(f: SiteFormState) {
    return {
      name: f.name,
      kind: f.kind,
      domains: f.domains.split(',').map((d) => d.trim()).filter(Boolean),
      listen_port: Number(f.listen_port),
      root_path: f.kind === 'static' ? (f.root_path || null) : null,
      upstream: f.kind === 'proxy' ? (f.upstream || null) : null,
      ssl_enabled: f.ssl_enabled,
      certificate_id: f.ssl_enabled ? (f.certificate_id || null) : null,
      options: buildOptions(f),
    };
  }

  async function create(e: FormEvent) {
    e.preventDefault();
    setError(null);
    setMessage('');
    try {
      await api('/sites', { method: 'POST', body: JSON.stringify({ host_id: 'local', ...payloadFromForm(form) }) });
      setMessage(t('common.success'));
      setForm({ ...EMPTY_SITE_FORM });
      void load();
    } catch (err) { setError(err); }
  }

  async function update(e: FormEvent) {
    e.preventDefault();
    if (!editingId) return;
    setError(null);
    try {
      const body = payloadFromForm(editForm);
      await api(`/sites/${editingId}`, { method: 'PATCH', body: JSON.stringify(body) });
      setMessage(t('sites.updated'));
      setEditingId(null);
      void load();
    } catch (err) { setError(err); }
  }

  async function remove(id: string) {
    if (!(await confirmDialog({ message: t('sites.deleteConfirm'), danger: true }))) return;
    try {
      await api(`/sites/${id}`, { method: 'DELETE' });
      void load();
    } catch (err) { setError(err); }
  }

  async function checkStatus(s: SiteDto) {
    setError(null);
    try {
      const st = await api<{ status: string; desired_hash?: string; observed_hash?: string; drift: boolean }>(`/sites/${s.id}/status`);
      setMessage(`${s.name}: ${st.status}${st.drift ? ` (${t('sites.drifted')})` : ''}`);
      void load();
    } catch (err) { setError(err); }
  }

  async function checkHealth(s: SiteDto) {
    setError(null);
    try {
      const res = await api<{ ok: boolean; probes: Array<{ domain: string; status_code?: number | null; error?: string | null; latency_ms?: number }> }>(`/sites/${s.id}/health`);
      const summary = res.probes.map((p) => `${p.domain}: ${p.status_code ?? p.error ?? '-'}`).join(', ');
      setMessage(`${s.name}: ${res.ok ? t('sites.healthy') : t('sites.unhealthy')}${summary ? ` · ${summary}` : ''}`);
    } catch (err) { setError(err); }
  }

  async function reapply(s: SiteDto) {
    setError(null);
    try {
      await api(`/sites/${s.id}/reapply`, { method: 'POST' });
      setMessage(`${s.name}: ${t('sites.reapplied')}`);
      void load();
    } catch (err) { setError(err); }
  }

  async function openVersions(s: SiteDto) {
    setError(null);
    try {
      const data = await api<{ items: SiteVersion[] }>(`/sites/${s.id}/versions`);
      setVersions(data.items);
      setVersionsFor(s.id);
    } catch (err) { setError(err); }
  }

  async function rollback(siteId: string, version: number) {
    if (!(await confirmDialog({ message: `${t('sites.rollbackConfirm')} v${version}?`, danger: true }))) return;
    setError(null);
    try {
      await api(`/sites/${siteId}/rollback`, { method: 'POST', body: JSON.stringify({ version }) });
      setMessage(`${t('sites.rolledBack')} v${version}`);
      void load();
      if (versionsFor === siteId) {
        const data = await api<{ items: SiteVersion[] }>(`/sites/${siteId}/versions`);
        setVersions(data.items);
      }
    } catch (err) { setError(err); }
  }

  function renderForm(f: SiteFormState, setF: (f: SiteFormState) => void, includeName: boolean) {
    return (
      <div className="form-grid">
        {includeName && <label>{t('common.name')}<input value={f.name} onChange={(e) => setF({ ...f, name: e.target.value })} required /></label>}
        <label>{t('sites.kind')}
          <select value={f.kind} onChange={(e) => setF({ ...f, kind: e.target.value })}>
            <option value="static">static</option>
            <option value="proxy">reverse_proxy</option>
          </select>
        </label>
        <label>{t('sites.domains')}<input placeholder="example.com, www.example.com" value={f.domains} onChange={(e) => setF({ ...f, domains: e.target.value })} required /></label>
        <label>{t('sites.listeningPort')}<input type="number" value={f.listen_port} onChange={(e) => setF({ ...f, listen_port: Number(e.target.value) })} /></label>
        {f.kind === 'static'
          ? <label>{t('sites.rootPath')}<input value={f.root_path} onChange={(e) => setF({ ...f, root_path: e.target.value })} /></label>
          : <label>{t('sites.upstream')}<input placeholder="http://127.0.0.1:3000" value={f.upstream} onChange={(e) => setF({ ...f, upstream: e.target.value })} /></label>}
        <label className="checkbox"><input type="checkbox" checked={f.ssl_enabled} onChange={(e) => setF({ ...f, ssl_enabled: e.target.checked })} /> {t('sites.ssl')}</label>
        {f.ssl_enabled && (
          <label>{t('sites.certificate')}
            <select value={f.certificate_id} onChange={(e) => setF({ ...f, certificate_id: e.target.value })} required>
              <option value="">-</option>
              {certs.map((c) => <option key={c.id} value={c.id}>{c.name} ({c.domains.join(', ')})</option>)}
            </select>
          </label>
        )}
        <label>{t('sites.maxBody')}<input placeholder="64m" value={f.client_max_body_size} onChange={(e) => setF({ ...f, client_max_body_size: e.target.value })} /></label>
        <label>{t('sites.proxyTimeout')}<input type="number" min={1} max={3600} placeholder="60" value={f.proxy_read_timeout} onChange={(e) => setF({ ...f, proxy_read_timeout: e.target.value })} /></label>
        <label className="checkbox"><input type="checkbox" checked={f.gzip} onChange={(e) => setF({ ...f, gzip: e.target.checked })} /> gzip</label>
        {f.ssl_enabled && <label className="checkbox"><input type="checkbox" checked={f.hsts} onChange={(e) => setF({ ...f, hsts: e.target.checked })} /> HSTS</label>}
        {f.kind === 'static' && <label className="checkbox"><input type="checkbox" checked={f.spa_fallback} onChange={(e) => setF({ ...f, spa_fallback: e.target.checked })} /> {t('sites.spaFallback')}</label>}
      </div>
    );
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
        <form onSubmit={create}>
          {renderForm(form, setForm, true)}
          <div><button className="btn btn-primary" disabled={!webServer?.installed || !webServer?.running}>{t('sites.create')}</button></div>
        </form>
      </Card>
      <Card>
        <Table head={[t('common.name'), t('sites.kind'), t('sites.domains'), 'Port', t('common.status'), 'Cert', 'v', '']}>
          {sites.length === 0 && <tr><td colSpan={8}><Empty /></td></tr>}
          {sites.map((s) => (
            <tr key={s.id}>
              <td>{s.name}</td><td>{s.kind}</td><td>{s.domains.join(', ')}</td><td>{s.listen_port ?? '-'}</td>
              <td>
                {s.status}{s.drift ? ` (${t('sites.drifted')})` : ''}
                {s.last_error ? <div className="muted small">{s.last_error}</div> : null}
              </td>
              <td>{s.ssl_enabled ? (certs.find((c) => c.id === s.certificate_id)?.name || s.certificate_id || '-') : '-'}</td>
              <td>{s.desired_version ?? 0}</td>
              <td className="row-actions">
                <button className="btn btn-sm" onClick={() => void checkStatus(s)}>{t('sites.checkStatus')}</button>
                <button className="btn btn-sm" onClick={() => void checkHealth(s)}>{t('sites.checkHealth')}</button>
                <button className="btn btn-sm" onClick={() => void reapply(s)}>{t('sites.reapply')}</button>
                <button className="btn btn-sm" onClick={() => { setEditingId(s.id); setEditForm(formFromSite(s)); }}>{t('common.edit')}</button>
                <button className="btn btn-sm" onClick={() => void openVersions(s)}>{t('sites.versions')}</button>
                <button className="btn btn-sm btn-danger" onClick={() => void remove(s.id)}>{t('common.delete')}</button>
              </td>
            </tr>
          ))}
        </Table>
      </Card>
      {editingId && (
        <Card title={`${t('common.edit')} · ${editingId}`} actions={
          <button className="btn btn-sm" onClick={() => setEditingId(null)}>{t('common.cancel')}</button>
        }>
          <form onSubmit={update}>
            {renderForm(editForm, setEditForm, false)}
            <button className="btn btn-primary">{t('common.save')}</button>
          </form>
        </Card>
      )}
      {versionsFor && (
        <Card title={`${t('sites.versions')} · ${versionsFor}`} actions={<button className="btn btn-sm" onClick={() => setVersionsFor(null)}>{t('common.cancel')}</button>}>
          <Table head={['Version', t('sites.action'), 'Config Hash', t('common.time'), '']}>
            {versions.length === 0 && <tr><td colSpan={5}><Empty /></td></tr>}
            {versions.map((v) => (
              <tr key={v.id}>
                <td>{v.version}</td><td>{v.action}</td><td className="mono">{v.config_hash.slice(0, 16)}…</td>
                <td>{formatTs(v.created_at)}</td>
                <td><button className="btn btn-sm" onClick={() => void rollback(versionsFor, v.version)}>{t('sites.rollback')}</button></td>
              </tr>
            ))}
          </Table>
        </Card>
      )}
    </>
  );
}

export function CertificatesPage() {
  const { t } = useApp();
  const [certs, setCerts] = useState<CertificateDto[]>([]);
  const [sites, setSites] = useState<SiteDto[]>([]);
  const [error, setError] = useState<unknown>(null);
  const [message, setMessage] = useState('');
  const [form, setForm] = useState({ name: '', cert_pem: '', key_pem: '' });
  const [acmeForm, setAcmeForm] = useState({
    name: '', domains: '', email: '',
    directory_url: 'https://acme-v02.api.letsencrypt.org/directory',
    auto_renew: true, site_id: '',
  });

  const load = useCallback(async () => {
    try {
      const [data, siteData] = await Promise.all([
        api<{ items: CertificateDto[] }>(`/certificates${qs({ host_id: 'local' })}`),
        api<{ items: SiteDto[] }>('/sites'),
      ]);
      setCerts(data.items);
      setSites(siteData.items);
      setError(null);
    } catch (err) { setError(err); }
  }, []);
  useEffect(() => { void load(); }, [load]);

  async function waitJob(jobId: string, label: string) {
    setMessage(`${label} (${jobId.slice(0, 8)})`);
    for (let i = 0; i < 180; i++) {
      await new Promise((resolve) => window.setTimeout(resolve, 1000));
      try {
        const job = await api<{ status: string; message?: string | null }>(`/jobs/${jobId}`);
        if (job.status === 'succeeded' || job.status === 'failed' || job.status === 'cancelled') {
          setMessage(`${label}: ${job.status}${job.message ? ` · ${job.message}` : ''}`);
          break;
        }
      } catch (err) { setError(err); break; }
    }
    void load();
  }

  async function issueAcme(e: FormEvent) {
    e.preventDefault();
    setError(null); setMessage('');
    try {
      const domains = acmeForm.domains.split(/[\s,]+/).map((d) => d.trim()).filter(Boolean);
      const job = await api<{ id: string }>('/certificates/acme', {
        method: 'POST',
        body: JSON.stringify({
          host_id: 'local',
          name: acmeForm.name || undefined,
          domains,
          email: acmeForm.email,
          directory_url: acmeForm.directory_url || undefined,
          auto_renew: acmeForm.auto_renew,
          site_id: acmeForm.site_id || undefined,
        }),
      });
      setAcmeForm({ ...acmeForm, name: '', domains: '' });
      void waitJob(job.id, t('certificates.acmeIssue'));
    } catch (err) { setError(err); }
  }

  async function renewAcme(c: CertificateDto) {
    setError(null); setMessage('');
    try {
      const job = await api<{ id: string }>(`/certificates/${c.id}/renew`, { method: 'POST' });
      void waitJob(job.id, `${t('certificates.acmeRenew')} ${c.name}`);
    } catch (err) { setError(err); }
  }

  async function upload(e: FormEvent) {
    e.preventDefault();
    setError(null);
    setMessage('');
    try {
      await api('/certificates', {
        method: 'POST',
        body: JSON.stringify({ host_id: 'local', name: form.name, cert_pem: form.cert_pem, key_pem: form.key_pem }),
      });
      setMessage(t('certificates.uploaded'));
      setForm({ name: '', cert_pem: '', key_pem: '' });
      void load();
    } catch (err) { setError(err); }
  }

  async function toggleAuto(c: CertificateDto) {
    setError(null);
    try {
      await api(`/certificates/${c.id}`, { method: 'PATCH', body: JSON.stringify({ auto_renew: !c.auto_renew }) });
      void load();
    } catch (err) { setError(err); }
  }

  async function remove(c: CertificateDto) {
    if (!(await confirmDialog({ message: t('certificates.deleteConfirm'), danger: true }))) return;
    setError(null);
    try {
      await api(`/certificates/${c.id}`, { method: 'DELETE' });
      void load();
    } catch (err) { setError(err); }
  }

  return (
    <>
      <PageHeader title={t('certificates.title')} actions={<button className="btn" onClick={() => void load()}>{t('common.refresh')}</button>} />
      <ErrorBox error={error} />
      {message && <div className="alert alert-ok">{message}</div>}
      <Card title={t('certificates.acmeTitle')}>
        <form className="form-grid" onSubmit={issueAcme}>
          <label>{t('common.name')} <small className="muted">({t('common.optional')})</small>
            <input value={acmeForm.name} onChange={(e) => setAcmeForm({ ...acmeForm, name: e.target.value })} />
          </label>
          <label>{t('certificates.acmeDomains')}
            <input value={acmeForm.domains} placeholder="example.com, www.example.com" onChange={(e) => setAcmeForm({ ...acmeForm, domains: e.target.value })} required />
          </label>
          <label>{t('certificates.acmeEmail')}
            <input type="email" value={acmeForm.email} placeholder="admin@example.com" onChange={(e) => setAcmeForm({ ...acmeForm, email: e.target.value })} required />
          </label>
          <label>{t('certificates.acmeDirectory')}
            <input value={acmeForm.directory_url} onChange={(e) => setAcmeForm({ ...acmeForm, directory_url: e.target.value })} required />
          </label>
          <label>{t('certificates.acmeSite')}
            <select value={acmeForm.site_id} onChange={(e) => setAcmeForm({ ...acmeForm, site_id: e.target.value })}>
              <option value="">{t('certificates.acmeNoneSite')}</option>
              {sites.map((s) => <option key={s.id} value={s.id}>{s.name} ({s.domains.join(', ')})</option>)}
            </select>
          </label>
          <label className="checkbox">
            <input type="checkbox" checked={acmeForm.auto_renew} onChange={(e) => setAcmeForm({ ...acmeForm, auto_renew: e.target.checked })} />
            {t('certificates.acmeAutoRenew')}
          </label>
          <div><button className="btn btn-primary">{t('certificates.acmeIssue')}</button></div>
        </form>
        <div className="muted small">{t('certificates.acmeHint')}</div>
      </Card>
      <Card title={t('certificates.upload')}>
        <form className="form-grid" onSubmit={upload}>
          <label>{t('common.name')}<input value={form.name} onChange={(e) => setForm({ ...form, name: e.target.value })} required /></label>
          <label>{t('certificates.pemCert')}<textarea rows={5} value={form.cert_pem} onChange={(e) => setForm({ ...form, cert_pem: e.target.value })} required /></label>
          <label>{t('certificates.pemKey')}<textarea rows={5} value={form.key_pem} onChange={(e) => setForm({ ...form, key_pem: e.target.value })} required /></label>
          <div><button className="btn btn-primary">{t('certificates.upload')}</button></div>
        </form>
      </Card>
      <Card>
        <Table head={[t('common.name'), 'Domains', 'Status', 'Expires', 'Fingerprint', 'Auto', '']}>
          {certs.length === 0 && <tr><td colSpan={7}><Empty /></td></tr>}
          {certs.map((c) => (
            <tr key={c.id}>
              <td>{c.name}<div className="muted small"><span className="badge">{c.source}</span> {c.issuer || ''}</div></td>
              <td>{c.domains.join(', ')}</td>
              <td>{c.status}</td>
              <td>{c.not_after ? formatTs(c.not_after) : '-'}</td>
              <td className="mono small">{c.fingerprint ? `${c.fingerprint.slice(0, 16)}…` : '-'}</td>
              <td><label className="checkbox"><input type="checkbox" checked={c.auto_renew} onChange={() => void toggleAuto(c)} /></label></td>
              <td className="row-actions">
                {c.source === 'acme' && <button className="btn btn-sm" onClick={() => void renewAcme(c)}>{t('certificates.acmeRenew')}</button>}
                <button className="btn btn-sm btn-danger" onClick={() => void remove(c)}>{t('common.delete')}</button>
              </td>
            </tr>
          ))}
        </Table>
      </Card>
    </>
  );
}
