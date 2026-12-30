import { useCallback, useEffect, useState } from 'react';
import { api } from '../api/client';
import { useApp } from '../app/context';
import { Card, Empty, ErrorBox, PageHeader, Table } from '../components/ui';
import { InstallComponentButton } from '../components/InstallComponentButton';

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
  const [catalog, setCatalog] = useState<Array<{ id: string; name: string; version: string; description: string; category: string }>>([]);
  const [stacks, setStacks] = useState<unknown[]>([]);
  const [docker, setDocker] = useState<ContainerStatus | null>(null);
  const [error, setError] = useState<unknown>(null);

  const load = useCallback(async () => {
    try {
      const [c, s, d] = await Promise.all([
        api<{ items: Array<{ id: string; name: string; version: string; description: string; category: string }> }>('/app-store/catalog'),
        api<{ items: unknown[] }>('/app-stacks'),
        api<ContainerStatus>('/containers/status'),
      ]);
      setCatalog(c.items);
      setStacks(s.items);
      setDocker(d);
      setError(null);
    } catch (err) { setError(err); }
  }, []);
  useEffect(() => { void load(); }, [load]);

  return (
    <>
      <PageHeader title={t('apps.title')} actions={<button className="btn" onClick={() => void load()}>{t('common.refresh')}</button>} />
      <ErrorBox error={error} />
      {docker && (!docker.installed || !docker.running) && (
        <div className="alert alert-warn">
          <p>{docker.installed ? t('components.dockerStopped') : t('components.dockerMissing')}</p>
          <InstallComponentButton component="docker" label={t('components.installDocker')} onInstalled={() => void load()} />
        </div>
      )}
      <Card title={t('apps.catalog')}>
        <div className="tile-grid">
          {catalog.map((item) => (
            <div className="tile" key={item.id}>
              <div className="tile-head"><strong>{item.name}</strong><span className="badge">{item.category}</span></div>
              <div className="muted">v{item.version}</div>
              <p>{item.description}</p>
            </div>
          ))}
        </div>
      </Card>
      <Card title={t('apps.stacks')}>
        {stacks.length === 0 ? <Empty /> : <pre>{JSON.stringify(stacks, null, 2)}</pre>}
      </Card>
    </>
  );
}
