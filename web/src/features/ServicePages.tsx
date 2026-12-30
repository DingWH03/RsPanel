import { useCallback, useEffect, useState, type FormEvent } from 'react';
import { api } from '../api/client';
import { useApp } from '../app/context';
import { Card, Empty, ErrorBox, PageHeader, Table } from '../components/ui';
import { InstallComponentButton } from '../components/InstallComponentButton';
import { formatTs } from '../lib/format';

export function DatabasesPage() {
  const { t } = useApp();
  const [data, setData] = useState<{ engines: Array<{ id: string; name: string; installed: boolean; service?: string | null }>; items: unknown[] } | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [host, setHost] = useState('127.0.0.1');
  const [port, setPort] = useState(3306);
  const [result, setResult] = useState('');

  const load = useCallback(async () => {
    try { setData(await api('/database-instances')); setError(null); } catch (err) { setError(err); }
  }, []);
  useEffect(() => { void load(); }, [load]);

  async function test() {
    setError(null); setResult('');
    try {
      await api('/database-instances/test-connection', { method: 'POST', body: JSON.stringify({ host, port }) });
      setResult('connection ok');
    } catch (err) { setError(err); }
  }

  return (
    <>
      <PageHeader title={t('databases.title')} actions={<button className="btn" onClick={() => void load()}>{t('common.refresh')}</button>} />
      <ErrorBox error={error} />
      {result && <div className="alert alert-ok">{result}</div>}
      <Card title={t('databases.engines')}>
        {data ? (
          <Table head={['Engine', 'Installed', 'Service']}>
            {data.engines.length === 0 && <tr><td colSpan={3}><Empty /></td></tr>}
            {data.engines.map((e) => (
              <tr key={e.id}><td>{e.name}</td><td>{e.installed ? 'yes' : 'no'}</td><td>{e.service || '-'}</td></tr>
            ))}
          </Table>
        ) : <div className="muted">{t('common.loading')}</div>}
      </Card>
      <Card title={t('databases.test')}>
        <div className="inline-form">
          <input value={host} onChange={(e) => setHost(e.target.value)} placeholder="host" />
          <input type="number" value={port} onChange={(e) => setPort(Number(e.target.value))} />
          <button className="btn btn-primary" onClick={() => void test()}>{t('databases.test')}</button>
        </div>
      </Card>
    </>
  );
}

interface ContainerStatus { host_id: string; installed: boolean; running: boolean; version?: string | null; compose_available: boolean; message?: string | null }
interface ContainerSummary { id: string; name: string; image: string; state: string; status: string }
interface ImageSummary { id: string; repository: string; tag: string; size: string }

export function ContainersPage() {
  const { t } = useApp();
  const [status, setStatus] = useState<ContainerStatus | null>(null);
  const [items, setItems] = useState<ContainerSummary[]>([]);
  const [images, setImages] = useState<ImageSummary[]>([]);
  const [error, setError] = useState<unknown>(null);
  const [message, setMessage] = useState('');

  const load = useCallback(async () => {
    try {
      const st = await api<ContainerStatus>('/containers/status');
      setStatus(st);
      if (st.installed && st.running) {
        const list = await api<{ items: ContainerSummary[]; message?: string }>('/containers');
        setItems(list.items);
      } else {
        setItems([]);
      }
      setError(null);
    } catch (err) { setError(err); }
  }, []);
  const loadImages = useCallback(async () => {
    try {
      const res = await api<{ items: ImageSummary[] }>('/images');
      setImages(res.items);
    } catch (err) { setError(err); }
  }, []);
  useEffect(() => { void load(); }, [load]);

  async function action(id: string, act: string) {
    setError(null); setMessage('');
    try {
      await api(`/containers/${id}/actions`, { method: 'POST', body: JSON.stringify({ action: act }) });
      setMessage(`${act} ✓`);
      void load();
    } catch (err) { setError(err); }
  }

  return (
    <>
      <PageHeader title={t('containers.title')} actions={<button className="btn" onClick={() => { void load(); void loadImages(); }}>{t('common.refresh')}</button>} />
      <ErrorBox error={error} />
      {message && <div className="alert alert-ok">{message}</div>}
      {status && (
        status.installed && status.running ? (
          <div className="alert alert-ok">
            {t('containers.status')}: Docker {status.version || 'available'}{status.compose_available ? ' · compose ✓' : ''}
          </div>
        ) : (
          <div className="alert alert-warn">
            <p>{status.installed ? t('components.dockerStopped') : t('components.dockerMissing')}</p>
            <InstallComponentButton component="docker" label={t('components.installDocker')} onInstalled={() => void load()} />
          </div>
        )
      )}
      <Card title="Containers">
        <Table head={[t('common.name'), 'Image', t('common.status'), '']}>
          {items.length === 0 && <tr><td colSpan={4}><Empty /></td></tr>}
          {items.map((c) => (
            <tr key={c.id}>
              <td>{c.name}</td><td className="mono">{c.image}</td><td>{c.state} ({c.status})</td>
              <td className="row-actions">
                <button className="btn btn-sm" onClick={() => void action(c.id, 'start')}>{t('containers.start')}</button>
                <button className="btn btn-sm" onClick={() => void action(c.id, 'restart')}>{t('containers.restart')}</button>
                <button className="btn btn-sm" onClick={() => void action(c.id, 'stop')}>{t('containers.stop')}</button>
              </td>
            </tr>
          ))}
        </Table>
      </Card>
      <Card title={t('containers.images')} actions={<button className="btn btn-sm" onClick={() => void loadImages()}>{t('common.refresh')}</button>}>
        <Table head={['Repository', 'Tag', 'ID', 'Size']}>
          {images.length === 0 && <tr><td colSpan={4}><Empty /></td></tr>}
          {images.map((i) => <tr key={`${i.id}-${i.tag}`}><td>{i.repository}</td><td>{i.tag}</td><td className="mono">{i.id}</td><td>{i.size}</td></tr>)}
        </Table>
      </Card>
    </>
  );
}

export function AppsPage() {
  const { t } = useApp();
  interface Source {
    id: string; name: string; kind: string; url: string; ref?: string | null; trust_mode: string;
    pinned_fingerprint?: string | null; pending_fingerprint?: string | null; enabled: boolean; auto_sync: boolean;
    last_sync_at?: number | null; last_commit?: string | null; last_error?: string | null;
    snapshot?: { commit: string; signature_status: string; status: string; fetched_at: number } | null;
  }
  interface CatalogItem {
    source_id: string; source_name?: string | null; source_kind?: string | null; id: string; name: string;
    summary?: string | null; categories: string[]; latest_version: string; versions: Array<{ version: string; deprecated: boolean; signature_status: string }>;
    signature_status: string; deprecated: boolean;
  }
  interface Detail { id: string; name: string; summary?: string | null; latest_version: string; versions: Array<{ version: string; readme?: string | null; manifest: unknown }> }
  const [sources, setSources] = useState<Source[]>([]);
  const [catalog, setCatalog] = useState<CatalogItem[]>([]);
  const [docker, setDocker] = useState<ContainerStatus | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [notice, setNotice] = useState('');
  const [search, setSearch] = useState('');
  const [detail, setDetail] = useState<Detail | null>(null);
  const [sourceForm, setSourceForm] = useState({ name: '', url: '', ref: 'main', trust_mode: 'tofu', pinned_fingerprint: '', auto_sync: false });

  const load = useCallback(async () => {
    try {
      const [src, cat, d] = await Promise.all([
        api<{ items: Source[] }>('/app-store/sources'),
        api<{ items: CatalogItem[] }>(`/app-store/catalog${search ? `?q=${encodeURIComponent(search)}` : ''}`),
        api<ContainerStatus>('/containers/status'),
      ]);
      setSources(src.items);
      setCatalog(cat.items);
      setDocker(d);
      setError(null);
    } catch (err) { setError(err); }
  }, [search]);
  useEffect(() => { void load(); }, [load]);

  async function addSource(e: FormEvent) {
    e.preventDefault();
    setError(null); setNotice('');
    try {
      await api('/app-store/sources', {
        method: 'POST',
        body: JSON.stringify({
          name: sourceForm.name, url: sourceForm.url, ref: sourceForm.ref || null,
          trust_mode: sourceForm.trust_mode, pinned_fingerprint: sourceForm.pinned_fingerprint || null,
          auto_sync: sourceForm.auto_sync,
        }),
      });
      setSourceForm({ name: '', url: '', ref: 'main', trust_mode: 'tofu', pinned_fingerprint: '', auto_sync: false });
      setNotice(t('apps.sourceAdded'));
      void load();
    } catch (err) { setError(err); }
  }

  async function syncSource(s: Source) {
    setError(null); setNotice('');
    try {
      const job = await api<{ id: string }>(`/app-store/sources/${s.id}/sync`, { method: 'POST' });
      setNotice(`${s.name}: ${t('apps.syncQueued')} (${job.id.slice(0, 8)})`);
      window.setTimeout(() => void load(), 2500);
    } catch (err) { setError(err); }
  }

  async function trustSource(s: Source) {
    if (!s.pending_fingerprint) return;
    if (!window.confirm(`${t('apps.trustConfirm')}\n${s.pending_fingerprint}`)) return;
    setError(null);
    try {
      await api(`/app-store/sources/${s.id}/trust`, { method: 'POST', body: JSON.stringify({ fingerprint: s.pending_fingerprint }) });
      setNotice(t('apps.trusted'));
      void load();
    } catch (err) { setError(err); }
  }

  async function toggleSource(s: Source) {
    setError(null);
    try {
      await api(`/app-store/sources/${s.id}`, { method: 'PATCH', body: JSON.stringify({ enabled: !s.enabled }) });
      void load();
    } catch (err) { setError(err); }
  }

  async function deleteSource(s: Source) {
    if (!window.confirm(`${t('apps.deleteSourceConfirm')} ${s.name}?`)) return;
    setError(null);
    try {
      await api(`/app-store/sources/${s.id}`, { method: 'DELETE' });
      void load();
    } catch (err) { setError(err); }
  }

  async function openDetail(item: CatalogItem) {
    setError(null);
    try {
      setDetail(await api<Detail>(`/app-store/catalog/${item.source_id}/${item.id}`));
    } catch (err) { setError(err); }
  }

  return (
    <>
      <PageHeader title={t('apps.title')} actions={<button className="btn" onClick={() => void load()}>{t('common.refresh')}</button>} />
      <ErrorBox error={error} />
      {notice && <div className="alert alert-info">{notice}</div>}
      {docker && (!docker.installed || !docker.running) && (
        <div className="alert alert-warn">
          <p>{docker.installed ? t('components.dockerStopped') : t('components.dockerMissing')}</p>
          <InstallComponentButton component="docker" label={t('components.installDocker')} onInstalled={() => void load()} />
        </div>
      )}
      <Card title={t('apps.sources')}>
        <form className="inline-form" onSubmit={addSource}>
          <input placeholder={t('common.name')} value={sourceForm.name} onChange={(e) => setSourceForm({ ...sourceForm, name: e.target.value })} required />
          <input placeholder="https://github.com/user/appstore.git" size={32} value={sourceForm.url} onChange={(e) => setSourceForm({ ...sourceForm, url: e.target.value })} required />
          <input placeholder="main" value={sourceForm.ref} onChange={(e) => setSourceForm({ ...sourceForm, ref: e.target.value })} />
          <select value={sourceForm.trust_mode} onChange={(e) => setSourceForm({ ...sourceForm, trust_mode: e.target.value })}>
            <option value="tofu">TOFU</option>
            <option value="pinned_key">pinned_key</option>
            <option value="allow_unsigned">allow_unsigned</option>
          </select>
          {sourceForm.trust_mode === 'pinned_key' && (
            <input placeholder="sha256:..." value={sourceForm.pinned_fingerprint} onChange={(e) => setSourceForm({ ...sourceForm, pinned_fingerprint: e.target.value })} />
          )}
          <label className="checkbox"><input type="checkbox" checked={sourceForm.auto_sync} onChange={(e) => setSourceForm({ ...sourceForm, auto_sync: e.target.checked })} /> auto</label>
          <button className="btn btn-primary">{t('apps.addSource')}</button>
        </form>
        <Table head={[t('common.name'), t('apps.trust'), t('common.status'), t('common.time'), t('apps.lastError'), '']}>
          {sources.length === 0 && <tr><td colSpan={6}><Empty /></td></tr>}
          {sources.map((s) => (
            <tr key={s.id}>
              <td>
                {s.name} <span className="badge">{s.kind}</span>
                <div className="muted small mono">{s.url}{s.ref ? `#${s.ref}` : ''}</div>
              </td>
              <td>
                {s.trust_mode}
                {s.pinned_fingerprint && <div className="muted small mono">{s.pinned_fingerprint.slice(0, 24)}…</div>}
                {s.pending_fingerprint && (
                  <div>
                    <div className="muted small mono">{s.pending_fingerprint}</div>
                    <button className="btn btn-sm btn-primary" onClick={() => void trustSource(s)}>{t('apps.trust')}</button>
                  </div>
                )}
              </td>
              <td>
                {s.enabled ? (s.snapshot ? s.snapshot.status : t('apps.notSynced')) : t('common.inactive')}
                {s.snapshot && <div className="muted small"><span className="badge">{s.snapshot.signature_status}</span> {s.snapshot.commit.slice(0, 8)}</div>}
              </td>
              <td>{s.last_sync_at ? formatTs(s.last_sync_at) : '-'}</td>
              <td className="muted small">{s.last_error || '-'}</td>
              <td className="row-actions">
                <button className="btn btn-sm btn-primary" onClick={() => void syncSource(s)} disabled={!s.enabled}>{t('apps.sync')}</button>
                <button className="btn btn-sm" onClick={() => void toggleSource(s)}>{s.enabled ? t('alerts.disable') : t('alerts.enable')}</button>
                {s.kind !== 'official' && <button className="btn btn-sm btn-danger" onClick={() => void deleteSource(s)}>{t('common.delete')}</button>}
              </td>
            </tr>
          ))}
        </Table>
      </Card>
      <Card title={t('apps.catalog')} actions={
        <div className="inline-form">
          <input placeholder={t('common.search')} value={search} onChange={(e) => setSearch(e.target.value)} onKeyDown={(e) => { if (e.key === 'Enter') void load(); }} />
          <button className="btn" onClick={() => void load()}>{t('common.search')}</button>
        </div>
      }>
        {catalog.length === 0 ? <div className="muted">{t('apps.catalogEmpty')}</div> : (
          <div className="tile-grid">
            {catalog.map((item) => (
              <div className="tile" key={`${item.source_id}/${item.id}`} onClick={() => void openDetail(item)} style={{ cursor: 'pointer' }}>
                <div className="tile-head"><strong>{item.name}</strong><span className="badge">{item.categories[0] || 'app'}</span></div>
                <div className="muted small">{item.source_name} · v{item.latest_version} · <span className="badge">{item.signature_status}</span></div>
                <p>{item.summary || '-'}</p>
              </div>
            ))}
          </div>
        )}
      </Card>
      {detail && (
        <Card title={`${detail.name} · ${detail.latest_version}`} actions={<button className="btn btn-sm" onClick={() => setDetail(null)}>{t('common.cancel')}</button>}>
          <div className="muted">{detail.summary}</div>
          {detail.versions.map((v) => (
            <details key={v.version}>
              <summary>v{v.version}</summary>
              {v.readme && <div className="log-view">{v.readme}</div>}
              <pre className="log-view">{JSON.stringify(v.manifest, null, 2)}</pre>
            </details>
          ))}
        </Card>
      )}
    </>
  );
}
