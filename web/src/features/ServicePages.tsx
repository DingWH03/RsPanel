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

interface ManifestVariable {
  key: string; label: string; description?: string; type: string; required?: boolean;
  default?: unknown; min?: number; max?: number; min_length?: number; max_length?: number;
  pattern?: string; options?: string[]; generate?: boolean;
}
interface Manifest { variables?: ManifestVariable[]; compose?: { template?: string; primary_service?: string } }
interface CatalogItem {
  source_id: string; source_name?: string | null; source_kind?: string | null; id: string; name: string;
  summary?: string | null; categories: string[]; latest_version: string;
  versions: Array<{ version: string; deprecated: boolean; signature_status: string }>;
  signature_status: string; deprecated: boolean;
}
interface CatalogDetail {
  source_id: string; id: string; name: string; summary?: string | null; latest_version: string;
  versions: Array<{ version: string; deprecated?: boolean; readme?: string | null; manifest: Manifest }>;
}
interface AppStack {
  id: string; host_id: string; name: string; compose_project?: string; source: string; source_id?: string | null;
  source_snapshot_id?: string | null; app_template_id?: string | null; app_template_version?: string | null;
  status: string; health_status?: string | null; compose_hash?: string | null; last_error?: string | null;
  observed?: Record<string, unknown> | null; created_at: number; updated_at: number;
  variables: Array<{ key: string; secret: boolean; value: unknown }>;
}
function semverParts(v: string): number[] {
  return (v.split(/[-+]/)[0] || '').split('.').map((x) => Number.parseInt(x, 10) || 0);
}
function semverNewer(a: string, b: string): boolean {
  const pa = semverParts(a); const pb = semverParts(b);
  for (let i = 0; i < Math.max(pa.length, pb.length, 3); i++) {
    if ((pa[i] || 0) !== (pb[i] || 0)) return (pa[i] || 0) > (pb[i] || 0);
  }
  return false;
}
function latestSemver(versions: Array<{ version: string; deprecated?: boolean }>): string | null {
  const active = versions.filter((v) => !v.deprecated);
  let best: string | null = null;
  for (const v of active) {
    if (!best || semverNewer(v.version, best)) best = v.version;
  }
  return best;
}

export function AppsPage() {
  const { t } = useApp();
  interface Source {
    id: string; name: string; kind: string; url: string; ref?: string | null; trust_mode: string;
    pinned_fingerprint?: string | null; pending_fingerprint?: string | null; enabled: boolean; auto_sync: boolean;
    last_sync_at?: number | null; last_commit?: string | null; last_error?: string | null;
    snapshot?: { commit: string; signature_status: string; status: string; fetched_at: number } | null;
  }
  const [sources, setSources] = useState<Source[]>([]);
  const [catalog, setCatalog] = useState<CatalogItem[]>([]);
  const [stacks, setStacks] = useState<AppStack[]>([]);
  const [docker, setDocker] = useState<ContainerStatus | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [notice, setNotice] = useState('');
  const [search, setSearch] = useState('');
  const [detail, setDetail] = useState<CatalogDetail | null>(null);
  const [sourceForm, setSourceForm] = useState({ name: '', url: '', ref: 'main', trust_mode: 'tofu', pinned_fingerprint: '', auto_sync: false });
  const [installName, setInstallName] = useState('');
  const [installVersion, setInstallVersion] = useState('');
  const [installVars, setInstallVars] = useState<Record<string, string | boolean>>({});
  const [stackLogs, setStackLogs] = useState<{ stack: AppStack; lines: string[]; truncated?: boolean } | null>(null);
  const [logQuery, setLogQuery] = useState('');
  const [upgradeTarget, setUpgradeTarget] = useState<{ stack: AppStack; version: string; manifest: Manifest; vars: Record<string, string | boolean> } | null>(null);

  const load = useCallback(async () => {
    try {
      const [src, cat, stk, d] = await Promise.all([
        api<{ items: Source[] }>('/app-store/sources'),
        api<{ items: CatalogItem[] }>(`/app-store/catalog${search ? `?q=${encodeURIComponent(search)}` : ''}`),
        api<{ items: AppStack[] }>('/app-stacks'),
        api<ContainerStatus>('/containers/status'),
      ]);
      setSources(src.items);
      setCatalog(cat.items);
      setStacks(stk.items);
      setDocker(d);
      setError(null);
    } catch (err) { setError(err); }
  }, [search]);
  useEffect(() => { void load(); }, [load]);

  async function watchJob(jobId: string, label: string) {
    setNotice(`${label}: ${t('apps.jobQueued')} (${jobId.slice(0, 8)})`);
    for (let i = 0; i < 120; i++) {
      await new Promise((resolve) => window.setTimeout(resolve, 1000));
      try {
        const job = await api<{ status: string; message?: string | null }>(`/jobs/${jobId}`);
        if (job.status === 'succeeded' || job.status === 'failed' || job.status === 'cancelled') {
          setNotice(`${label}: ${job.status}${job.message ? ` · ${job.message}` : ''}`);
          break;
        }
      } catch (err) { setError(err); break; }
    }
    void load();
  }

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
      void watchJob(job.id, `${s.name} ${t('apps.sync')}`);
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

  function manifestFor(d: CatalogDetail, version: string): Manifest {
    return d.versions.find((v) => v.version === version)?.manifest || d.versions[0]?.manifest || {};
  }

  function initialVars(manifest: Manifest, existing?: AppStack): Record<string, string | boolean> {
    const out: Record<string, string | boolean> = {};
    const existingMap = new Map<string, unknown>();
    for (const v of existing?.variables || []) existingMap.set(v.key, v.value);
    for (const v of manifest.variables || []) {
      if (v.type === 'secret') {
        out[v.key] = '';
      } else if (v.type === 'boolean') {
        const ev = existingMap.get(v.key);
        out[v.key] = typeof ev === 'boolean' ? ev : typeof v.default === 'boolean' ? v.default : false;
      } else if (existingMap.has(v.key) && existingMap.get(v.key) !== null && existingMap.get(v.key) !== undefined) {
        out[v.key] = String(existingMap.get(v.key));
      } else if (v.default !== undefined && v.default !== null) {
        out[v.key] = String(v.default);
      } else if (v.type === 'select' && v.options?.length) {
        out[v.key] = v.options[0];
      } else {
        out[v.key] = '';
      }
    }
    return out;
  }

  function payloadVars(manifest: Manifest, ui: Record<string, string | boolean>): Record<string, unknown> {
    const out: Record<string, unknown> = {};
    for (const v of manifest.variables || []) {
      const raw = ui[v.key];
      if (v.type === 'secret') {
        if (typeof raw === 'string' && raw !== '') out[v.key] = raw;
        continue;
      }
      if (raw === undefined) continue;
      if (v.type === 'boolean') {
        out[v.key] = Boolean(raw);
        continue;
      }
      const s = String(raw);
      if (s === '') continue;
      if (v.type === 'number' || v.type === 'port') {
        const n = Number(s);
        out[v.key] = Number.isFinite(n) ? n : s;
      } else {
        out[v.key] = s;
      }
    }
    return out;
  }

  function renderVariableFields(
    manifest: Manifest,
    values: Record<string, string | boolean>,
    setValues: (next: Record<string, string | boolean>) => void,
  ) {
    return (manifest.variables || []).map((v) => {
      const label = `${v.label}${v.required ? ' *' : ''}`;
      const val = values[v.key];
      const update = (next: string | boolean) => setValues({ ...values, [v.key]: next });
      return (
        <label key={v.key} className="field">
          <span>{label}</span>
          {v.type === 'boolean' ? (
            <input type="checkbox" checked={Boolean(val)} onChange={(e) => update(e.target.checked)} />
          ) : v.type === 'select' ? (
            <select value={String(val ?? '')} onChange={(e) => update(e.target.value)}>
              {(v.options || []).map((o) => <option key={o} value={o}>{o}</option>)}
            </select>
          ) : v.type === 'secret' ? (
            <input
              type="password"
              autoComplete="new-password"
              value={String(val ?? '')}
              placeholder={v.generate ? t('apps.secretAuto') : t('apps.secretHint')}
              onChange={(e) => update(e.target.value)}
            />
          ) : v.type === 'number' || v.type === 'port' ? (
            <input
              type="number"
              min={v.min ?? (v.type === 'port' ? 1 : undefined)}
              max={v.max ?? (v.type === 'port' ? 65535 : undefined)}
              value={String(val ?? '')}
              onChange={(e) => update(e.target.value)}
            />
          ) : (
            <input
              value={String(val ?? '')}
              placeholder={v.default !== undefined ? String(v.default) : ''}
              onChange={(e) => update(e.target.value)}
            />
          )}
          {v.description && <small className="muted">{v.description}</small>}
        </label>
      );
    });
  }

  async function openDetail(item: CatalogItem) {
    setError(null);
    try {
      const d = await api<CatalogDetail>(`/app-store/catalog/${item.source_id}/${item.id}`);
      const version = latestSemver(d.versions) || d.latest_version;
      setDetail({ ...d, source_id: d.source_id || item.source_id });
      setInstallName(item.id);
      setInstallVersion(version);
      setInstallVars(initialVars(manifestFor(d, version)));
      setUpgradeTarget(null);
    } catch (err) { setError(err); }
  }

  async function installApp(e: FormEvent) {
    e.preventDefault();
    if (!detail) return;
    setError(null); setNotice('');
    try {
      const manifest = manifestFor(detail, installVersion);
      const job = await api<{ id: string }>('/app-store/install', {
        method: 'POST',
        body: JSON.stringify({
          host_id: 'local', source_id: detail.source_id, app_id: detail.id,
          version: installVersion, name: installName || detail.id,
          variables: payloadVars(manifest, installVars),
        }),
      });
      setDetail(null);
      void watchJob(job.id, `${detail.name} ${t('apps.install')}`);
    } catch (err) { setError(err); }
  }

  async function stackAction(stack: AppStack, action: string) {
    setError(null); setNotice('');
    try {
      const job = await api<{ id: string }>(`/app-stacks/${stack.id}/actions`, {
        method: 'POST', body: JSON.stringify({ action }),
      });
      void watchJob(job.id, `${stack.name} ${action}`);
    } catch (err) { setError(err); }
  }

  async function deleteStack(stack: AppStack) {
    if (!window.confirm(`${t('apps.uninstallConfirm')} ${stack.name}?`)) return;
    setError(null); setNotice('');
    try {
      await api(`/app-stacks/${stack.id}`, { method: 'DELETE' });
      setNotice(`${stack.name}: ${t('apps.uninstalled')}`);
      if (stackLogs?.stack.id === stack.id) setStackLogs(null);
      if (upgradeTarget?.stack.id === stack.id) setUpgradeTarget(null);
      void load();
    } catch (err) { setError(err); }
  }

  async function loadStackLogs(stack: AppStack, q = logQuery) {
    setError(null);
    try {
      const res = await api<{ lines: string[]; truncated?: boolean }>(
        `/app-stacks/${stack.id}/logs?tail=200${q ? `&q=${encodeURIComponent(q)}` : ''}`,
      );
      setStackLogs({ stack, lines: res.lines, truncated: res.truncated });
    } catch (err) { setError(err); }
  }

  async function openUpgrade(stack: AppStack) {
    if (!stack.source_id || !stack.app_template_id) return;
    setError(null);
    try {
      const d = await api<CatalogDetail>(`/app-store/catalog/${stack.source_id}/${stack.app_template_id}`);
      const version = latestSemver(d.versions) || d.latest_version;
      const manifest = manifestFor(d, version);
      setUpgradeTarget({ stack, version, manifest, vars: initialVars(manifest, stack) });
    } catch (err) { setError(err); }
  }

  async function submitUpgrade(e: FormEvent) {
    e.preventDefault();
    if (!upgradeTarget) return;
    setError(null); setNotice('');
    try {
      const job = await api<{ id: string }>(`/app-store/install/${upgradeTarget.stack.id}/upgrade`, {
        method: 'POST',
        body: JSON.stringify({
          version: upgradeTarget.version,
          variables: payloadVars(upgradeTarget.manifest, upgradeTarget.vars),
        }),
      });
      const label = `${upgradeTarget.stack.name} v${upgradeTarget.version}`;
      setUpgradeTarget(null);
      void watchJob(job.id, label);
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
        <Card title={`${detail.name} · ${t('apps.install')}`} actions={<button className="btn btn-sm" onClick={() => setDetail(null)}>{t('common.cancel')}</button>}>
          <div className="muted">{detail.summary}</div>
          <form className="stack-form" onSubmit={installApp}>
            <label className="field">
              <span>{t('apps.installName')}</span>
              <input value={installName} onChange={(e) => setInstallName(e.target.value)} required />
            </label>
            <label className="field">
              <span>{t('apps.version')}</span>
              <select
                value={installVersion}
                onChange={(e) => {
                  const v = e.target.value;
                  setInstallVersion(v);
                  setInstallVars(initialVars(manifestFor(detail, v)));
                }}
              >
                {detail.versions.map((v) => (
                  <option key={v.version} value={v.version}>v{v.version}{v.deprecated ? ' (deprecated)' : ''}</option>
                ))}
              </select>
            </label>
            {renderVariableFields(manifestFor(detail, installVersion), installVars, setInstallVars)}
            <button className="btn btn-primary">{t('apps.install')}</button>
          </form>
          {detail.versions.map((v) => (
            <details key={v.version}>
              <summary>v{v.version}</summary>
              {v.readme && <div className="log-view">{v.readme}</div>}
              <pre className="log-view">{JSON.stringify(v.manifest, null, 2)}</pre>
            </details>
          ))}
        </Card>
      )}
      {upgradeTarget && (
        <Card title={`${t('apps.upgrade')} ${upgradeTarget.stack.name} → v${upgradeTarget.version}`} actions={<button className="btn btn-sm" onClick={() => setUpgradeTarget(null)}>{t('common.cancel')}</button>}>
          <form className="stack-form" onSubmit={submitUpgrade}>
            {renderVariableFields(upgradeTarget.manifest, upgradeTarget.vars, (next) => setUpgradeTarget({ ...upgradeTarget, vars: next }))}
            <button className="btn btn-primary">{t('apps.upgrade')}</button>
          </form>
        </Card>
      )}
      <Card title={t('apps.stacks')} actions={<button className="btn btn-sm" onClick={() => void load()}>{t('common.refresh')}</button>}>
        <Table head={[t('common.name'), t('apps.source'), t('common.status'), t('apps.version'), t('apps.lastError'), t('common.actions')]}>
          {stacks.length === 0 && <tr><td colSpan={6}><Empty /></td></tr>}
          {stacks.map((s) => {
            const catalogItem = catalog.find((c) => c.source_id === s.source_id && c.id === s.app_template_id);
            const newer = catalogItem ? latestSemver(catalogItem.versions) : null;
            const canUpgrade = Boolean(s.source === 'template' && newer && s.app_template_version && semverNewer(newer, s.app_template_version));
            const busy = ['installing', 'upgrading', 'applying', 'stopping'].includes(s.status);
            return (
              <tr key={s.id}>
                <td>
                  <strong>{s.name}</strong>
                  <div className="muted small mono">{s.compose_project}</div>
                  {s.observed && Array.isArray(s.observed.containers) && (
                    <div className="muted small">{t('apps.containers')}: {(s.observed.containers as unknown[]).length}</div>
                  )}
                </td>
                <td>
                  <span className="badge">{s.source}</span>
                  {s.source_id && <div className="muted small">{s.source_id}</div>}
                </td>
                <td>
                  <span className="badge">{s.status}</span>
                  {s.health_status && <div className="muted small">{s.health_status}</div>}
                </td>
                <td>{s.app_template_version ? `v${s.app_template_version}` : '-'}</td>
                <td className="muted small">{s.last_error || '-'}</td>
                <td className="row-actions">
                  <button className="btn btn-sm" disabled={busy} onClick={() => void stackAction(s, 'up')}>{t('apps.up')}</button>
                  <button className="btn btn-sm" disabled={busy} onClick={() => void stackAction(s, 'down')}>{t('apps.down')}</button>
                  <button className="btn btn-sm" disabled={busy} onClick={() => void stackAction(s, 'restart')}>{t('apps.restart')}</button>
                  <button className="btn btn-sm" disabled={busy} onClick={() => void stackAction(s, 'reapply')}>{t('apps.reapply')}</button>
                  <button className="btn btn-sm" onClick={() => void loadStackLogs(s, '')}>{t('apps.logs')}</button>
                  {canUpgrade && <button className="btn btn-sm btn-primary" disabled={busy} onClick={() => void openUpgrade(s)}>{t('apps.upgrade')} v{newer}</button>}
                  <button className="btn btn-sm btn-danger" disabled={busy} onClick={() => void deleteStack(s)}>{t('apps.uninstall')}</button>
                </td>
              </tr>
            );
          })}
        </Table>
      </Card>
      {stackLogs && (
        <Card title={`${t('apps.logs')} · ${stackLogs.stack.name}`} actions={
          <div className="inline-form">
            <input placeholder={t('common.search')} value={logQuery} onChange={(e) => setLogQuery(e.target.value)} />
            <button className="btn btn-sm" onClick={() => void loadStackLogs(stackLogs.stack, logQuery)}>{t('common.search')}</button>
            <button className="btn btn-sm" onClick={() => setStackLogs(null)}>{t('common.cancel')}</button>
          </div>
        }>
          <pre className="log-view">{stackLogs.lines.length > 0 ? stackLogs.lines.join('\n') : '(empty)'}</pre>
          {stackLogs.truncated && <div className="muted">{t('logs.truncated')}</div>}
        </Card>
      )}
    </>
  );
}
