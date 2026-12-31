import { useCallback, useEffect, useState } from 'react';
import { api, apiUrl, qs } from '../api/client';
import { useApp } from '../app/context';
import { Card, Empty, ErrorBox, PageHeader, Table } from '../components/ui';
import { formatBytes, formatTs } from '../lib/format';
import { confirmDialog } from '../components/confirm';

type TabKey = 'panel' | 'services' | 'sites' | 'containers' | 'stacks' | 'access';

interface LogResult {
  lines: string[];
  truncated?: boolean;
  message?: string;
  path?: string;
}

interface ArchiveInfo {
  name: string;
  size: number;
  mtime_ms: number;
}

interface AccessEvent {
  id: string;
  ts: number;
  kind: string;
  username?: string | null;
  source_ip?: string | null;
  source_port?: number | null;
  target?: string | null;
  result: string;
  detail?: unknown;
}

interface AccessStats {
  days: number;
  total: number;
  failures: number;
  truncated?: boolean;
  by_kind: Array<{ kind: string; count: number }>;
  daily: Array<{ day: string; total: number; failures: number }>;
}

interface ServiceItem { unit: string; description: string; active_state: string }
interface SiteItem { id: string; name: string }
interface ContainerItem { id: string; name: string; image: string }
interface StackItem { id: string; name: string; status: string }

function LogView({ result, filename }: { result: LogResult | null; filename: string }) {
  const { t } = useApp();
  if (!result) return <div className="muted">{t('common.empty')}</div>;
  function download() {
    if (!result) return;
    const blob = new Blob([result.lines.join('\n') + '\n'], { type: 'text/plain' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = filename;
    a.click();
    URL.revokeObjectURL(url);
  }
  return (
    <>
      {result.message && <div className="alert alert-warn">{result.message}</div>}
      <div className="inline-form">
        {result.path && <span className="muted mono">{result.path}</span>}
        <button className="btn btn-sm" onClick={download} disabled={result.lines.length === 0}>{t('logs.downloadCurrent')}</button>
      </div>
      <pre className="log-view">{result.lines.length > 0 ? result.lines.join('\n') : '(empty)'}</pre>
      {result.truncated && <div className="muted">{t('logs.truncated')}</div>}
    </>
  );
}

interface SshSession {
  username: string;
  tty: string;
  source_ip?: string | null;
  login_time: string;
  idle: string;
  pid?: number | null;
}

export function LogsPage() {
  const { t } = useApp();
  const [tab, setTab] = useState<TabKey>('panel');
  const [follow, setFollow] = useState(false);
  const [sshSessions, setSshSessions] = useState<SshSession[]>([]);
  const [error, setError] = useState<unknown>(null);

  // panel logs
  const [source, setSource] = useState<'server' | 'agent' | 'ctl'>('server');
  const [panelLevel, setPanelLevel] = useState('');
  const [panelQ, setPanelQ] = useState('');
  const [panelLines, setPanelLines] = useState(200);
  const [panelResult, setPanelResult] = useState<LogResult | null>(null);
  const [archives, setArchives] = useState<ArchiveInfo[]>([]);

  // unit logs
  const [services, setServices] = useState<ServiceItem[]>([]);
  const [unit, setUnit] = useState('');
  const [unitQ, setUnitQ] = useState('');
  const [unitLines, setUnitLines] = useState(200);
  const [unitResult, setUnitResult] = useState<LogResult | null>(null);

  // site logs
  const [sites, setSites] = useState<SiteItem[]>([]);
  const [siteId, setSiteId] = useState('');
  const [siteKind, setSiteKind] = useState<'access' | 'error'>('access');
  const [siteQ, setSiteQ] = useState('');
  const [siteLines, setSiteLines] = useState(200);
  const [siteResult, setSiteResult] = useState<LogResult | null>(null);

  // container logs
  const [containers, setContainers] = useState<ContainerItem[]>([]);
  const [containerId, setContainerId] = useState('');
  const [containerQ, setContainerQ] = useState('');
  const [containerTail, setContainerTail] = useState(200);
  const [timestamps, setTimestamps] = useState(true);
  const [containerResult, setContainerResult] = useState<LogResult | null>(null);
  const [containerMessage, setContainerMessage] = useState('');

  // compose stack logs
  const [stacks, setStacks] = useState<StackItem[]>([]);
  const [stackId, setStackId] = useState('');
  const [stackService, setStackService] = useState('');
  const [stackQ, setStackQ] = useState('');
  const [stackLines, setStackLines] = useState(200);
  const [stackResult, setStackResult] = useState<LogResult | null>(null);

  // access events
  const [accessKind, setAccessKind] = useState('');
  const [accessUser, setAccessUser] = useState('');
  const [accessEvents, setAccessEvents] = useState<AccessEvent[]>([]);
  const [accessStats, setAccessStats] = useState<AccessStats | null>(null);

  const loadPanel = useCallback(async () => {
    setError(null);
    try {
      setPanelResult(
        await api<LogResult>(
          `/hosts/local/logs/panel${qs({ source, lines: panelLines, level: panelLevel, q: panelQ })}`,
        ),
      );
    } catch (err) {
      setError(err);
    }
  }, [source, panelLines, panelLevel, panelQ]);

  const loadArchives = useCallback(async () => {
    try {
      const data = await api<{ archives: ArchiveInfo[] }>(`/hosts/local/logs/panel/archives${qs({ source })}`);
      setArchives(data.archives || []);
    } catch (err) {
      setError(err);
    }
  }, [source]);

  const loadUnit = useCallback(async () => {
    if (!unit) return;
    setError(null);
    try {
      setUnitResult(
        await api<LogResult>(
          `/hosts/local/logs/units/${encodeURIComponent(unit)}${qs({ lines: unitLines, q: unitQ })}`,
        ),
      );
    } catch (err) {
      setError(err);
    }
  }, [unit, unitLines, unitQ]);

  const loadSite = useCallback(async () => {
    if (!siteId) return;
    setError(null);
    try {
      setSiteResult(
        await api<LogResult>(`/sites/${siteId}/logs${qs({ kind: siteKind, lines: siteLines, q: siteQ })}`),
      );
    } catch (err) {
      setError(err);
    }
  }, [siteId, siteKind, siteLines, siteQ]);

  const loadContainer = useCallback(async () => {
    if (!containerId) return;
    setError(null);
    try {
      setContainerResult(
        await api<LogResult>(
          `/containers/${encodeURIComponent(containerId)}/logs${qs({
            tail: containerTail,
            timestamps,
            q: containerQ,
          })}`,
        ),
      );
    } catch (err) {
      setError(err);
    }
  }, [containerId, containerTail, timestamps, containerQ]);

  const loadStack = useCallback(async () => {
    if (!stackId) return;
    setError(null);
    try {
      setStackResult(
        await api<LogResult>(
          `/app-stacks/${encodeURIComponent(stackId)}/logs${qs({
            tail: stackLines,
            q: stackQ,
            service: stackService || undefined,
          })}`,
        ),
      );
    } catch (err) {
      setError(err);
    }
  }, [stackId, stackLines, stackQ, stackService]);

  const loadAccess = useCallback(async () => {
    setError(null);
    try {
      const [data, stats] = await Promise.all([
        api<{ items: AccessEvent[] }>(
          `/hosts/local/access-events${qs({ kind: accessKind, username: accessUser, limit: 200 })}`,
        ),
        api<AccessStats>('/hosts/local/access-events/stats?days=7'),
      ]);
      setAccessEvents(data.items);
      setAccessStats(stats);
      try {
        const sessions = await api<{ items: SshSession[] }>('/hosts/local/ssh-sessions');
        setSshSessions(sessions.items || []);
      } catch {
        setSshSessions([]);
      }
    } catch (err) {
      setError(err);
    }
  }, [accessKind, accessUser]);

  useEffect(() => {
    if (tab === 'panel') {
      if (!follow) void loadPanel();
      void loadArchives();
    }
  }, [tab, follow, loadPanel, loadArchives]);

  useEffect(() => {
    if (tab !== 'services' || services.length > 0) return;
    api<{ items: ServiceItem[] }>('/hosts/local/services')
      .then((data) => {
        setServices(data.items);
        if (!unit && data.items.length > 0) setUnit(data.items[0].unit);
      })
      .catch((err) => setError(err));
  }, [tab, services.length, unit]);

  useEffect(() => {
    if (tab !== 'sites' || sites.length > 0) return;
    api<{ items: SiteItem[] }>('/sites')
      .then((data) => {
        setSites(data.items);
        if (!siteId && data.items.length > 0) setSiteId(data.items[0].id);
      })
      .catch((err) => setError(err));
  }, [tab, sites.length, siteId]);

  useEffect(() => {
    if (tab !== 'containers') return;
    api<{ items: ContainerItem[]; message?: string }>('/containers')
      .then((data) => {
        setContainers(data.items);
        if (!containerId && data.items.length > 0) setContainerId(data.items[0].id);
        if (data.items.length === 0) setContainerMessage(data.message || t('components.dockerMissing'));
      })
      .catch((err) => {
        setContainers([]);
        setContainerMessage(err instanceof Error ? err.message : t('components.dockerMissing'));
      });
  }, [tab, containerId, t]);

  useEffect(() => {
    if (tab !== 'stacks' || stacks.length > 0) return;
    api<{ items: StackItem[] }>('/app-stacks')
      .then((data) => {
        setStacks(data.items);
        if (!stackId && data.items.length > 0) setStackId(data.items[0].id);
      })
      .catch((err) => setError(err));
  }, [tab, stacks.length, stackId]);

  useEffect(() => {
    if (tab === 'stacks' && stackId) void loadStack();
  }, [tab, stackId, loadStack]);

  useEffect(() => {
    if (tab === 'access') void loadAccess();
  }, [tab, loadAccess]);

  useEffect(() => {
    if (!follow || tab !== 'access') return;
    const timer = window.setInterval(() => void loadAccess(), 3000);
    return () => window.clearInterval(timer);
  }, [follow, tab, loadAccess]);

  useEffect(() => {
    if (!follow || tab === 'access' || tab === 'stacks') return;
    let params: Record<string, string | number | boolean | undefined> = { target: tab };
    if (tab === 'panel') {
      params = { ...params, source, lines: panelLines, level: panelLevel, q: panelQ };
      setPanelResult({ lines: [] });
    } else if (tab === 'services') {
      if (!unit) return;
      params = { ...params, unit, lines: unitLines, q: unitQ };
      setUnitResult({ lines: [] });
    } else if (tab === 'sites') {
      if (!siteId) return;
      params = { ...params, site_id: siteId, kind: siteKind, lines: siteLines, q: siteQ };
      setSiteResult({ lines: [] });
    } else if (tab === 'containers') {
      if (!containerId) return;
      params = { ...params, id: containerId, lines: containerTail, q: containerQ, timestamps };
      setContainerResult({ lines: [] });
    }
    const es = new EventSource(apiUrl(`/hosts/local/logs/stream${qs(params)}`));
    es.onmessage = (ev) => {
      try {
        const data = JSON.parse(ev.data) as { lines?: string[]; error?: { code?: string; detail?: string } };
        if (data.error) {
          setError(new Error(data.error.detail || data.error.code || 'stream error'));
          return;
        }
        const incoming = data.lines || [];
        if (incoming.length === 0) return;
        const append = (prev: LogResult | null): LogResult => ({
          ...(prev || {}),
          lines: [...(prev?.lines || []), ...incoming].slice(-2000),
        });
        if (tab === 'panel') setPanelResult(append);
        else if (tab === 'services') setUnitResult(append);
        else if (tab === 'sites') setSiteResult(append);
        else if (tab === 'containers') setContainerResult(append);
      } catch {
        // ignore malformed SSE payload
      }
    };
    return () => es.close();
  }, [
    follow, tab, source, panelLines, panelLevel, panelQ,
    unit, unitLines, unitQ, siteId, siteKind, siteLines, siteQ,
    containerId, containerTail, containerQ, timestamps,
  ]);

  async function cleanupLogs(target: 'panel_archive' | 'site_logs') {
    if (!(await confirmDialog({ message: t('logs.cleanupConfirm'), danger: true }))) return;
    setError(null);
    try {
      await api('/hosts/local/logs/cleanup', {
        method: 'POST',
        body: JSON.stringify({ target, confirm: true, source, older_than_days: 14 }),
      });
      if (target === 'panel_archive') void loadArchives();
    } catch (err) { setError(err); }
  }

  const tabs: Array<{ key: TabKey; label: string }> = [
    { key: 'panel', label: t('logs.tabPanel') },
    { key: 'services', label: t('logs.tabServices') },
    { key: 'sites', label: t('logs.tabSites') },
    { key: 'containers', label: t('logs.tabContainers') },
    { key: 'stacks', label: t('logs.tabStacks') },
    { key: 'access', label: t('logs.tabAccess') },
  ];

  return (
    <>
      <PageHeader title={t('logs.title')} actions={
        <label className="checkbox">
          <input type="checkbox" checked={follow} onChange={(e) => setFollow(e.target.checked)} />
          {t('logs.follow')}
        </label>
      } />
      <div className="tab-bar">
        {tabs.map((item) => (
          <button
            key={item.key}
            className={`btn ${tab === item.key ? 'btn-primary' : ''}`}
            onClick={() => setTab(item.key)}
          >
            {item.label}
          </button>
        ))}
      </div>
      <ErrorBox error={error} />

      {tab === 'panel' && (
        <>
          <Card>
            <div className="inline-form">
              <select value={source} onChange={(e) => setSource(e.target.value as 'server' | 'agent' | 'ctl')}>
                <option value="server">server</option>
                <option value="agent">agent</option>
                <option value="ctl">ctl</option>
              </select>
              <select value={panelLevel} onChange={(e) => setPanelLevel(e.target.value)}>
                <option value="">{t('logs.allLevels')}</option>
                <option value="error">error</option>
                <option value="warn">warn</option>
                <option value="info">info</option>
                <option value="debug">debug</option>
              </select>
              <input
                placeholder={t('logs.keyword')}
                value={panelQ}
                onChange={(e) => setPanelQ(e.target.value)}
              />
              <input
                type="number"
                min={1}
                max={2000}
                value={panelLines}
                onChange={(e) => setPanelLines(Number(e.target.value))}
              />
              <button className="btn btn-primary" onClick={() => void loadPanel()}>
                {t('common.refresh')}
              </button>
              <button className="btn" onClick={() => void loadArchives()}>
                {t('logs.archives')}
              </button>
              <button className="btn" onClick={() => void cleanupLogs('panel_archive')}>
                {t('logs.cleanupPanel')}
              </button>
              <button className="btn" onClick={() => void cleanupLogs('site_logs')}>
                {t('logs.cleanupSites')}
              </button>
            </div>
          </Card>
          <Card>
            <LogView result={panelResult} filename={`rspanel-${source}.log`} />
          </Card>
          {archives.length > 0 && (
            <Card title={t('logs.archives')}>
              <Table head={[t('common.name'), t('logs.size'), t('common.time'), '']}>
                {archives.map((a) => (
                  <tr key={a.name}>
                    <td className="mono">{a.name}</td>
                    <td>{formatBytes(a.size)}</td>
                    <td>{formatTs(a.mtime_ms)}</td>
                    <td>
                      <a
                        className="btn btn-sm"
                        href={apiUrl(`/hosts/local/logs/panel/archives/${encodeURIComponent(a.name)}${qs({ source })}`)}
                      >
                        {t('logs.download')}
                      </a>
                    </td>
                  </tr>
                ))}
              </Table>
            </Card>
          )}
        </>
      )}

      {tab === 'services' && (
        <>
          <Card>
            <div className="inline-form">
              <select value={unit} onChange={(e) => setUnit(e.target.value)}>
                {services.map((s) => (
                  <option key={s.unit} value={s.unit}>
                    {s.unit} ({s.active_state})
                  </option>
                ))}
              </select>
              <input placeholder={t('logs.keyword')} value={unitQ} onChange={(e) => setUnitQ(e.target.value)} />
              <input type="number" min={1} max={2000} value={unitLines} onChange={(e) => setUnitLines(Number(e.target.value))} />
              <button className="btn btn-primary" onClick={() => void loadUnit()}>
                {t('common.refresh')}
              </button>
            </div>
          </Card>
          <Card>
            <LogView result={unitResult} filename={`${unit || "unit"}.log`} />
          </Card>
        </>
      )}

      {tab === 'sites' && (
        <>
          <Card>
            {sites.length === 0 ? (
              <Empty />
            ) : (
              <div className="inline-form">
                <select value={siteId} onChange={(e) => setSiteId(e.target.value)}>
                  {sites.map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}
                </select>
                <select value={siteKind} onChange={(e) => setSiteKind(e.target.value as 'access' | 'error')}>
                  <option value="access">access</option>
                  <option value="error">error</option>
                </select>
                <input placeholder={t('logs.keyword')} value={siteQ} onChange={(e) => setSiteQ(e.target.value)} />
                <input type="number" min={1} max={2000} value={siteLines} onChange={(e) => setSiteLines(Number(e.target.value))} />
                <button className="btn btn-primary" onClick={() => void loadSite()}>
                  {t('common.refresh')}
                </button>
              </div>
            )}
          </Card>
          <Card>
            <LogView result={siteResult} filename={`site-${siteKind}.log`} />
          </Card>
        </>
      )}

      {tab === 'containers' && (
        <>
          <Card>
            {containerMessage && <div className="alert alert-warn">{containerMessage}</div>}
            {containers.length === 0 ? (
              <Empty />
            ) : (
              <div className="inline-form">
                <select value={containerId} onChange={(e) => setContainerId(e.target.value)}>
                  {containers.map((c) => <option key={c.id} value={c.id}>{c.name || c.id}</option>)}
                </select>
                <input placeholder={t('logs.keyword')} value={containerQ} onChange={(e) => setContainerQ(e.target.value)} />
                <input type="number" min={1} max={2000} value={containerTail} onChange={(e) => setContainerTail(Number(e.target.value))} />
                <label className="checkbox">
                  <input type="checkbox" checked={timestamps} onChange={(e) => setTimestamps(e.target.checked)} />
                  timestamps
                </label>
                <button className="btn btn-primary" onClick={() => void loadContainer()}>
                  {t('common.refresh')}
                </button>
              </div>
            )}
          </Card>
          <Card>
            <LogView result={containerResult} filename={`container.log`} />
          </Card>
        </>
      )}

      {tab === 'stacks' && (
        <>
          <Card>
            {stacks.length === 0 ? (
              <Empty />
            ) : (
              <div className="inline-form">
                <select value={stackId} onChange={(e) => setStackId(e.target.value)}>
                  {stacks.map((s) => <option key={s.id} value={s.id}>{s.name} ({s.status})</option>)}
                </select>
                <input placeholder="service (optional)" value={stackService} onChange={(e) => setStackService(e.target.value)} />
                <input placeholder={t('logs.keyword')} value={stackQ} onChange={(e) => setStackQ(e.target.value)} />
                <input type="number" min={1} max={2000} value={stackLines} onChange={(e) => setStackLines(Number(e.target.value))} />
                <button className="btn btn-primary" onClick={() => void loadStack()}>
                  {t('common.refresh')}
                </button>
              </div>
            )}
          </Card>
          <Card>
            <LogView result={stackResult} filename="stack.log" />
          </Card>
        </>
      )}

      {tab === 'access' && (
        <>
          <Card>
            <div className="inline-form">
              <select value={accessKind} onChange={(e) => setAccessKind(e.target.value)}>
                <option value="">{t('logs.allKinds')}</option>
                <option value="panel_login">panel_login</option>
                <option value="panel_login_failed">panel_login_failed</option>
                <option value="panel_logout">panel_logout</option>
                <option value="panel_setup">panel_setup</option>
                <option value="ssh_login">ssh_login</option>
                <option value="ssh_login_failed">ssh_login_failed</option>
              </select>
              <input placeholder={t('logs.username')} value={accessUser} onChange={(e) => setAccessUser(e.target.value)} />
              <button className="btn btn-primary" onClick={() => void loadAccess()}>
                {t('common.refresh')}
              </button>
            </div>
          </Card>
          <Card title={t('logs.failureStats')}>
            {!accessStats ? <Empty /> : (
              <>
                <div className="stat-grid">
                  <div className="stat"><div className="stat-label">{t('logs.statsTotal')}</div><div className="stat-value small">{accessStats.total}</div></div>
                  <div className="stat"><div className="stat-label">{t('logs.statsFailures')}</div><div className="stat-value small">{accessStats.failures}</div></div>
                </div>
                <div className="bar-chart">
                  {accessStats.daily.map((d) => {
                    const max = Math.max(1, ...accessStats.daily.map((x) => x.total));
                    return (
                      <div key={d.day} className="bar-col" title={`${d.day}: total ${d.total}, failures ${d.failures}`}>
                        <div className="bar-stack">
                          <div className="bar-fill" style={{ height: `${Math.max(2, (d.total / max) * 100)}%` }} />
                          {d.failures > 0 && <div className="bar-fail" style={{ height: `${(d.failures / max) * 100}%` }} />}
                        </div>
                        <div className="muted small">{d.day.slice(5)}</div>
                      </div>
                    );
                  })}
                </div>
                <div className="inline-form">
                  {accessStats.by_kind.map((k) => (
                    <span key={k.kind} className="badge">{k.kind}: {k.count}</span>
                  ))}
                </div>
              </>
            )}
          </Card>
          <Card title={t('logs.sshSessions')}>
            <Table head={[t('logs.username'), 'TTY', 'From', t('logs.loginTime'), t('logs.idle'), 'PID']}>
              {sshSessions.length === 0 && <tr><td colSpan={6}><Empty /></td></tr>}
              {sshSessions.map((s) => (
                <tr key={`${s.tty}-${s.pid}`}>
                  <td>{s.username}</td>
                  <td className="mono">{s.tty}</td>
                  <td>{s.source_ip || '-'}</td>
                  <td>{s.login_time}</td>
                  <td>{s.idle}</td>
                  <td className="mono">{s.pid ?? '-'}</td>
                </tr>
              ))}
            </Table>
          </Card>
          <Card>
            <Table head={[t('common.time'), t('logs.kind'), t('logs.username'), 'IP', 'Port', 'Target', t('audit.result')]}>
              {accessEvents.length === 0 && <tr><td colSpan={7}><Empty /></td></tr>}
              {accessEvents.map((ev) => (
                <tr key={ev.id}>
                  <td>{formatTs(ev.ts)}</td>
                  <td className="mono">{ev.kind}</td>
                  <td>{ev.username || '-'}</td>
                  <td>{ev.source_ip || '-'}</td>
                  <td>{ev.source_port ?? '-'}</td>
                  <td>{ev.target || '-'}</td>
                  <td>{ev.result}</td>
                </tr>
              ))}
            </Table>
          </Card>
        </>
      )}
    </>
  );
}
