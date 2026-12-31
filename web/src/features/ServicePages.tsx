import { useCallback, useEffect, useRef, useState, type FormEvent } from 'react';
import { Terminal } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import '@xterm/xterm/css/xterm.css';
import { api, apiUrl, basePath } from '../api/client';
import { useApp } from '../app/context';
import { Badge, Card, Empty, ErrorBox, PageHeader, Table } from '../components/ui';
import { InstallComponentButton } from '../components/InstallComponentButton';
import { formatTs } from '../lib/format';
import { confirmDialog, promptDialog } from '../components/confirm';

interface DatabaseCapability {
  engine: string; installed: boolean; version?: string | null; client?: string | null; service?: string | null;
}
interface DatabaseInstance {
  id: string; host_id: string; engine: string; version?: string | null; name: string;
  listen_host: string; port: number; service_name?: string | null; managed: string; status: string;
  admin_user?: string | null; has_password: boolean; observed?: Record<string, unknown> | null;
  last_checked_at?: number | null; last_error?: string | null; created_at: number; updated_at: number;
}
interface DatabaseAccount {
  id: string; username: string; kind: string; database_name?: string | null;
  privileges?: { host?: string; grants?: Array<{ database: string; privileges: string[] }> } | null;
  has_password: boolean; created_at: number;
}
interface DatabaseInstanceDetail extends DatabaseInstance { accounts: DatabaseAccount[] }
interface DbEntry { name: string; keys?: number }
interface DbUserEntry {
  username: string; host: string; managed_id?: string; has_password?: boolean;
  grants?: Array<{ database: string; privileges: string[] }>;
}

export function DatabasesPage() {
  const { t } = useApp();
  const [engines, setEngines] = useState<DatabaseCapability[]>([]);
  const [instances, setInstances] = useState<DatabaseInstance[]>([]);
  const [error, setError] = useState<unknown>(null);
  const [message, setMessage] = useState('');
  const [host, setHost] = useState('127.0.0.1');
  const [port, setPort] = useState(3306);
  const [result, setResult] = useState('');
  const [installForm, setInstallForm] = useState({
    engine: 'mysql', name: '', port: '', listen_host: '127.0.0.1', admin_user: '', admin_password: '',
  });
  const [adoptForm, setAdoptForm] = useState({
    engine: 'mysql', name: '', listen_host: '127.0.0.1', port: '3306',
    admin_user: '', admin_password: '', service_name: '',
  });
  const [detail, setDetail] = useState<DatabaseInstanceDetail | null>(null);
  const [dbs, setDbs] = useState<DbEntry[]>([]);
  const [users, setUsers] = useState<DbUserEntry[]>([]);
  const [dbForm, setDbForm] = useState({ name: '', charset: '', collation: '', owner: '' });
  const [userForm, setUserForm] = useState({
    username: '', password: '', user_host: 'localhost', grant_db: '', grant_privs: 'ALL',
  });
  const [grantForm, setGrantForm] = useState({ username: '', user_host: 'localhost', database: '', privileges: 'ALL', revoke: false });
  const [revealed, setRevealed] = useState<{ username: string; password: string; host: string; port: number } | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    try {
      const data = await api<{ engines: DatabaseCapability[]; items: DatabaseInstance[] }>('/database-instances?host_id=local');
      setEngines(data.engines || []);
      setInstances(data.items || []);
      setError(null);
    } catch (err) { setError(err); }
  }, []);
  useEffect(() => { void load(); }, [load]);

  async function waitJob(jobId: string, label: string) {
    setMessage(`${label}: ${jobId.slice(0, 8)}`);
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

  async function test() {
    setError(null); setResult('');
    try {
      await api('/database-instances/test-connection', { method: 'POST', body: JSON.stringify({ host, port }) });
      setResult('connection ok');
    } catch (err) { setError(err); }
  }

  async function installDb(e: FormEvent) {
    e.preventDefault();
    setError(null); setMessage(''); setBusy(true);
    try {
      const body: Record<string, unknown> = {
        host_id: 'local', engine: installForm.engine, listen_host: installForm.listen_host,
      };
      if (installForm.name.trim()) body.name = installForm.name.trim();
      if (installForm.port.trim()) body.port = Number(installForm.port);
      if (installForm.admin_user.trim()) body.admin_user = installForm.admin_user.trim();
      if (installForm.admin_password) body.admin_password = installForm.admin_password;
      const job = await api<{ id: string }>('/database-instances/install', { method: 'POST', body: JSON.stringify(body) });
      void waitJob(job.id, t('databases.install'));
    } catch (err) { setError(err); } finally { setBusy(false); }
  }

  async function adoptDb(e: FormEvent) {
    e.preventDefault();
    setError(null); setMessage(''); setBusy(true);
    try {
      const body: Record<string, unknown> = {
        host_id: 'local', engine: adoptForm.engine, listen_host: adoptForm.listen_host,
        port: Number(adoptForm.port), admin_password: adoptForm.admin_password,
      };
      if (adoptForm.name.trim()) body.name = adoptForm.name.trim();
      if (adoptForm.admin_user.trim()) body.admin_user = adoptForm.admin_user.trim();
      if (adoptForm.service_name.trim()) body.service_name = adoptForm.service_name.trim();
      const created = await api<DatabaseInstance>( '/database-instances/adopt', { method: 'POST', body: JSON.stringify(body) });
      setMessage(t('databases.adopted'));
      setAdoptForm({ ...adoptForm, name: '', admin_password: '' });
      await load();
      await openDetail(created);
    } catch (err) { setError(err); } finally { setBusy(false); }
  }

  async function act(inst: DatabaseInstance, action: string) {
    setError(null); setMessage('');
    try {
      await api(`/database-instances/${inst.id}/actions`, { method: 'POST', body: JSON.stringify({ action }) });
      setMessage(`${inst.name}: ${action} ✓`);
      await load();
      if (detail?.id === inst.id) await openDetail(inst);
    } catch (err) { setError(err); }
  }

  async function forget(inst: DatabaseInstance) {
    if (!(await confirmDialog({ message: `${t('databases.forgetConfirm')} ${inst.name}?`, danger: true }))) return;
    setError(null); setMessage('');
    try {
      await api(`/database-instances/${inst.id}?forget=true`, { method: 'DELETE' });
      setMessage(t('databases.forgotten'));
      if (detail?.id === inst.id) { setDetail(null); setDbs([]); setUsers([]); setRevealed(null); }
      await load();
    } catch (err) { setError(err); }
  }

  async function openDetail(inst: DatabaseInstance) {
    setError(null); setRevealed(null);
    try {
      const d = await api<DatabaseInstanceDetail>(`/database-instances/${inst.id}`);
      setDetail(d);
      try {
        const dbData = await api<{ items: DbEntry[] }>(`/database-instances/${inst.id}/databases`);
        setDbs(dbData.items || []);
      } catch (err) { setDbs([]); setError(err); }
      try {
        const userData = await api<{ items: DbUserEntry[] }>(`/database-instances/${inst.id}/users`);
        setUsers(userData.items || []);
      } catch (err) { setUsers([]); setError(err); }
    } catch (err) { setError(err); }
  }

  async function refreshDetail() {
    if (!detail) return;
    await openDetail(detail);
  }

  async function createDb(e: FormEvent) {
    e.preventDefault();
    if (!detail) return;
    setError(null); setMessage('');
    try {
      await api(`/database-instances/${detail.id}/databases`, {
        method: 'POST',
        body: JSON.stringify({
          name: dbForm.name,
          charset: dbForm.charset || undefined,
          collation: dbForm.collation || undefined,
          owner: dbForm.owner || undefined,
        }),
      });
      setMessage(`${t('databases.createDatabase')}: ${dbForm.name} ✓`);
      setDbForm({ name: '', charset: '', collation: '', owner: '' });
      await refreshDetail();
    } catch (err) { setError(err); }
  }

  async function dropDb(name: string) {
    if (!detail || !(await confirmDialog({ message: `${t('databases.dropConfirm')} ${name}?`, danger: true }))) return;
    setError(null); setMessage('');
    try {
      await api(`/database-instances/${detail.id}/databases/${encodeURIComponent(name)}?confirm_name=${encodeURIComponent(name)}`, { method: 'DELETE' });
      setMessage(`${name} ${t('databases.dropped')}`);
      await refreshDetail();
    } catch (err) { setError(err); }
  }

  async function createUser(e: FormEvent) {
    e.preventDefault();
    if (!detail) return;
    setError(null); setMessage('');
    try {
      const grants = userForm.grant_db.trim()
        ? [{ database: userForm.grant_db.trim(), privileges: userForm.grant_privs.split(/[,\s]+/).filter(Boolean) }]
        : [];
      await api(`/database-instances/${detail.id}/users`, {
        method: 'POST',
        body: JSON.stringify({
          username: userForm.username,
          password: userForm.password,
          user_host: userForm.user_host || 'localhost',
          grants,
        }),
      });
      setMessage(`${t('databases.createUser')}: ${userForm.username} ✓`);
      setUserForm({ ...userForm, username: '', password: '', grant_db: '' });
      await refreshDetail();
    } catch (err) { setError(err); }
  }

  async function alterUser(username: string, host: string, body: Record<string, unknown>) {
    if (!detail) return;
    await api(`/database-instances/${detail.id}/users/${encodeURIComponent(username)}`, {
      method: 'PATCH',
      body: JSON.stringify({ user_host: host, ...body }),
    });
  }

  async function resetUserPassword(username: string, host: string) {
    const pw = await promptDialog({
      message: `${t('databases.resetPassword')} ${username}@${host}`,
      label: t('auth.password'),
      title: t('databases.resetPassword'),
      inputType: 'password',
      danger: true,
    });
    if (!pw) return;
    setError(null); setMessage('');
    try {
      await alterUser(username, host, { password: pw });
      setMessage(`${username}: ${t('databases.passwordChanged')}`);
      await refreshDetail();
    } catch (err) { setError(err); }
  }

  async function deleteUser(username: string, host: string) {
    if (!detail || !(await confirmDialog({ message: `${t('databases.deleteUserConfirm')} ${username}@${host}?`, danger: true }))) return;
    setError(null); setMessage('');
    try {
      await api(`/database-instances/${detail.id}/users/${encodeURIComponent(username)}?confirm=true&host=${encodeURIComponent(host)}`, { method: 'DELETE' });
      setMessage(`${username} ${t('databases.userDeleted')}`);
      await refreshDetail();
    } catch (err) { setError(err); }
  }

  async function submitGrant(e: FormEvent) {
    e.preventDefault();
    if (!detail) return;
    setError(null); setMessage('');
    try {
      const grants = [{ database: grantForm.database, privileges: grantForm.privileges.split(/[,\s]+/).filter(Boolean) }];
      await alterUser(grantForm.username, grantForm.user_host || 'localhost', grantForm.revoke ? { revoke: grants } : { grants });
      setMessage(`${grantForm.username}: ${grantForm.revoke ? t('databases.revoke') : t('databases.grant')} ✓`);
      await refreshDetail();
    } catch (err) { setError(err); }
  }

  async function revealAdmin() {
    if (!detail) return;
    setError(null);
    try {
      const data = await api<{ username: string; password: string; host: string; port: number }>(
        `/database-instances/${detail.id}/reveal-credential`, { method: 'POST', body: JSON.stringify({ kind: 'admin' }) },
      );
      setRevealed(data);
    } catch (err) { setError(err); }
  }

  async function testAuth() {
    if (!detail) return;
    setError(null); setMessage('');
    try {
      const res = await api<{ version?: string | null }>(`/database-instances/${detail.id}/test-connection`, { method: 'POST' });
      setMessage(`${t('databases.testAuth')}: ok${res.version ? ` (${res.version})` : ''}`);
    } catch (err) { setError(err); }
  }

  return (
    <>
      <PageHeader title={t('databases.title')} actions={<button className="btn" onClick={() => void load()}>{t('common.refresh')}</button>} />
      <ErrorBox error={error} />
      {message && <div className="alert alert-info">{message}</div>}
      {result && <div className="alert alert-ok">{result}</div>}
      <Card title={t('databases.engines')}>
        <Table head={[t('databases.engine'), t('databases.installed'), t('databases.version'), t('databases.service')]}>
          {engines.length === 0 && <tr><td colSpan={4}><Empty /></td></tr>}
          {engines.map((e) => (
            <tr key={e.engine}>
              <td>{e.engine}</td>
              <td>{e.installed ? 'yes' : 'no'}</td>
              <td className="muted small">{e.version || '-'}</td>
              <td>{e.service || '-'}</td>
            </tr>
          ))}
        </Table>
      </Card>
      <Card title={t('databases.instances')} actions={<button className="btn btn-sm" onClick={() => void load()}>{t('common.refresh')}</button>}>
        <Table head={[t('common.name'), t('databases.engine'), t('databases.managed'), t('common.status'), `${t('databases.hostPort')}`, t('common.actions')]}>
          {instances.length === 0 && <tr><td colSpan={6}><Empty /></td></tr>}
          {instances.map((i) => (
            <tr key={i.id}>
              <td><strong>{i.name}</strong><div className="muted small">{i.version || '-'} · {i.service_name || '-'}</div></td>
              <td>{i.engine}</td>
              <td><span className="badge">{i.managed}</span></td>
              <td>{i.status}{i.last_error && <div className="muted small">{i.last_error}</div>}</td>
              <td className="mono small">{i.listen_host}:{i.port}</td>
              <td className="row-actions">
                <button className="btn btn-sm btn-primary" onClick={() => void openDetail(i)}>{t('common.detail')}</button>
                <button className="btn btn-sm" onClick={() => void act(i, 'start')}>{t('databases.start')}</button>
                <button className="btn btn-sm" onClick={() => void act(i, 'stop')}>{t('databases.stop')}</button>
                <button className="btn btn-sm" onClick={() => void act(i, 'restart')}>{t('databases.restart')}</button>
                <button className="btn btn-sm btn-danger" onClick={() => void forget(i)}>{t('databases.forget')}</button>
              </td>
            </tr>
          ))}
        </Table>
      </Card>
      <Card title={t('databases.install')}>
        <form className="form-grid" onSubmit={installDb}>
          <label>{t('databases.engine')}
            <select value={installForm.engine} onChange={(e) => setInstallForm({ ...installForm, engine: e.target.value })}>
              <option value="mysql">MySQL / MariaDB</option>
              <option value="postgresql">PostgreSQL</option>
              <option value="redis">Redis</option>
            </select>
          </label>
          <label>{t('common.name')}
            <input value={installForm.name} placeholder={t('common.optional')} onChange={(e) => setInstallForm({ ...installForm, name: e.target.value })} />
          </label>
          <label>{t('databases.port')}
            <input type="number" value={installForm.port} placeholder="3306 / 5432 / 6379" onChange={(e) => setInstallForm({ ...installForm, port: e.target.value })} />
          </label>
          <label>{t('databases.adminUser')}
            <input value={installForm.admin_user} placeholder="root / postgres / default" onChange={(e) => setInstallForm({ ...installForm, admin_user: e.target.value })} />
          </label>
          <label>{t('databases.adminPassword')}
            <input type="password" autoComplete="new-password" value={installForm.admin_password} placeholder={t('databases.passwordAuto')} onChange={(e) => setInstallForm({ ...installForm, admin_password: e.target.value })} />
          </label>
          <div><button className="btn btn-primary" disabled={busy}>{t('databases.install')}</button></div>
        </form>
      </Card>
      <Card title={t('databases.adopt')}>
        <form className="form-grid" onSubmit={adoptDb}>
          <label>{t('databases.engine')}
            <select value={adoptForm.engine} onChange={(e) => setAdoptForm({ ...adoptForm, engine: e.target.value })}>
              <option value="mysql">MySQL / MariaDB</option>
              <option value="postgresql">PostgreSQL</option>
              <option value="redis">Redis</option>
            </select>
          </label>
          <label>{t('common.name')}
            <input value={adoptForm.name} placeholder={t('common.optional')} onChange={(e) => setAdoptForm({ ...adoptForm, name: e.target.value })} />
          </label>
          <label>{t('databases.listenHost')}
            <input value={adoptForm.listen_host} onChange={(e) => setAdoptForm({ ...adoptForm, listen_host: e.target.value })} required />
          </label>
          <label>{t('databases.port')}
            <input type="number" value={adoptForm.port} onChange={(e) => setAdoptForm({ ...adoptForm, port: e.target.value })} required />
          </label>
          <label>{t('databases.adminUser')}
            <input value={adoptForm.admin_user} placeholder="root / postgres / default" onChange={(e) => setAdoptForm({ ...adoptForm, admin_user: e.target.value })} />
          </label>
          <label>{t('databases.adminPassword')}
            <input type="password" autoComplete="new-password" value={adoptForm.admin_password} onChange={(e) => setAdoptForm({ ...adoptForm, admin_password: e.target.value })} required />
          </label>
          <label>{t('databases.service')}
            <input value={adoptForm.service_name} placeholder={t('common.optional')} onChange={(e) => setAdoptForm({ ...adoptForm, service_name: e.target.value })} />
          </label>
          <div><button className="btn btn-primary" disabled={busy}>{t('databases.adopt')}</button></div>
        </form>
      </Card>
      <Card title={t('databases.test')}>
        <div className="inline-form">
          <input value={host} onChange={(e) => setHost(e.target.value)} placeholder="host" />
          <input type="number" value={port} onChange={(e) => setPort(Number(e.target.value))} />
          <button className="btn btn-primary" onClick={() => void test()}>{t('databases.test')}</button>
        </div>
      </Card>
      {detail && (
        <Card title={`${detail.name} · ${detail.engine} ${detail.listen_host}:${detail.port}`} actions={<button className="btn btn-sm" onClick={() => setDetail(null)}>{t('common.cancel')}</button>}>
          <div className="inline-form">
            <span className="badge">{detail.managed}</span>
            <span className="badge">{detail.status}</span>
            <span className="muted small">{t('databases.adminUser')}: {detail.admin_user}</span>
            <button className="btn btn-sm" onClick={() => void testAuth()}>{t('databases.testAuth')}</button>
            <button className="btn btn-sm" onClick={() => void revealAdmin()}>{t('databases.reveal')}</button>
            <button className="btn btn-sm" onClick={() => void refreshDetail()}>{t('common.refresh')}</button>
          </div>
          {revealed && (
            <div className="alert alert-warn">
              <strong>{t('databases.revealTitle')}</strong> ({revealed.username}@{revealed.host}:{revealed.port}) · <span className="mono">{revealed.password}</span>
              <div className="muted small">{t('databases.revealWarning')}</div>
              <button className="btn btn-sm" onClick={() => setRevealed(null)}>{t('common.cancel')}</button>
            </div>
          )}
          <h4>{t('databases.databases')}</h4>
          <Table head={[t('common.name'), '']}>
            {dbs.length === 0 && <tr><td colSpan={2}><Empty /></td></tr>}
            {dbs.map((d) => (
              <tr key={d.name}>
                <td>{d.name}{d.keys !== undefined && <span className="muted small"> ({d.keys} keys)</span>}</td>
                <td className="row-actions">
                  {!['redis'].includes(detail.engine) && <button className="btn btn-sm btn-danger" onClick={() => void dropDb(d.name)}>{t('databases.dropDatabase')}</button>}
                </td>
              </tr>
            ))}
          </Table>
          {detail.engine !== 'redis' && (
            <form className="form-grid" onSubmit={createDb}>
              <label>{t('databases.databaseName')}<input value={dbForm.name} onChange={(e) => setDbForm({ ...dbForm, name: e.target.value })} required /></label>
              <label>{t('databases.charset')}<input value={dbForm.charset} placeholder={t('common.optional')} onChange={(e) => setDbForm({ ...dbForm, charset: e.target.value })} /></label>
              <label>{t('databases.collation')}<input value={dbForm.collation} placeholder={t('common.optional')} onChange={(e) => setDbForm({ ...dbForm, collation: e.target.value })} /></label>
              <label>{t('databases.owner')}<input value={dbForm.owner} placeholder={t('common.optional')} onChange={(e) => setDbForm({ ...dbForm, owner: e.target.value })} /></label>
              <div><button className="btn btn-primary">{t('databases.createDatabase')}</button></div>
            </form>
          )}
          <h4>{t('databases.users')}</h4>
          <Table head={[t('databases.username'), t('databases.userHost'), t('databases.grants'), t('common.actions')]}>
            {users.length === 0 && <tr><td colSpan={4}><Empty /></td></tr>}
            {users.map((u) => (
              <tr key={`${u.username}@${u.host}`}>
                <td>{u.username}{u.managed_id && <span className="badge">{t('databases.managed')}</span>}</td>
                <td>{u.host}</td>
                <td className="muted small">{u.grants && u.grants.length > 0 ? u.grants.map((g) => `${g.database}: ${g.privileges.join(', ')}`).join('; ') : '-'}</td>
                <td className="row-actions">
                  {detail.engine !== 'redis' && (
                    <>
                      <button className="btn btn-sm" onClick={() => void resetUserPassword(u.username, u.host)}>{t('databases.resetPassword')}</button>
                      <button className="btn btn-sm btn-danger" onClick={() => void deleteUser(u.username, u.host)}>{t('common.delete')}</button>
                    </>
                  )}
                </td>
              </tr>
            ))}
          </Table>
          {detail.engine !== 'redis' && (
            <>
              <form className="form-grid" onSubmit={createUser}>
                <label>{t('databases.username')}<input value={userForm.username} onChange={(e) => setUserForm({ ...userForm, username: e.target.value })} required /></label>
                <label>{t('databases.adminPassword')}<input type="password" autoComplete="new-password" value={userForm.password} onChange={(e) => setUserForm({ ...userForm, password: e.target.value })} required /></label>
                <label>{t('databases.userHost')}<input value={userForm.user_host} onChange={(e) => setUserForm({ ...userForm, user_host: e.target.value })} required /></label>
                <label>{t('databases.grantDatabase')}<input value={userForm.grant_db} placeholder={t('common.optional')} onChange={(e) => setUserForm({ ...userForm, grant_db: e.target.value })} /></label>
                <label>{t('databases.grantPrivileges')}<input value={userForm.grant_privs} onChange={(e) => setUserForm({ ...userForm, grant_privs: e.target.value })} /></label>
                <div><button className="btn btn-primary">{t('databases.createUser')}</button></div>
              </form>
              <form className="form-grid" onSubmit={submitGrant}>
                <label>{t('databases.username')}<input value={grantForm.username} onChange={(e) => setGrantForm({ ...grantForm, username: e.target.value })} required /></label>
                <label>{t('databases.userHost')}<input value={grantForm.user_host} onChange={(e) => setGrantForm({ ...grantForm, user_host: e.target.value })} required /></label>
                <label>{t('databases.grantDatabase')}<input value={grantForm.database} onChange={(e) => setGrantForm({ ...grantForm, database: e.target.value })} required /></label>
                <label>{t('databases.grantPrivileges')}<input value={grantForm.privileges} onChange={(e) => setGrantForm({ ...grantForm, privileges: e.target.value })} required /></label>
                <label className="checkbox"><input type="checkbox" checked={grantForm.revoke} onChange={(e) => setGrantForm({ ...grantForm, revoke: e.target.checked })} /> {t('databases.revoke')}</label>
                <div><button className="btn btn-primary">{grantForm.revoke ? t('databases.revoke') : t('databases.grant')}</button></div>
              </form>
            </>
          )}
        </Card>
      )}
    </>
  );
}

interface ContainerStatus { host_id: string; installed: boolean; running: boolean; version?: string | null; compose_available: boolean; message?: string | null }
interface ContainerSummary { id: string; name: string; image: string; state: string; status: string; ports?: string }
interface ContainerStats {
  id: string; name: string; cpu_percent: string; memory_usage: string; memory_percent: string;
  network_io: string; block_io: string; pids: string;
}
interface ImageSummary { id: string; repository: string; tag: string; size: string; created: string }
interface NetworkItem { id: string; name: string; driver: string; scope: string; builtin: boolean }
interface VolumeItem { name: string; driver: string; scope: string }
interface DaemonConfigState {
  present: boolean; docker_installed: boolean;
  config: { 'registry-mirrors'?: string[]; 'log-driver'?: string; 'log-opts'?: Record<string, string>; 'live-restore'?: boolean };
}

function ContainerExecPanel({ containerId, onClose }: { containerId: string; onClose: () => void }) {
  const { t } = useApp();
  const boxRef = useRef<HTMLDivElement | null>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const wsRef = useRef<WebSocket | null>(null);
  const sessionRef = useRef<string | null>(null);
  const [status, setStatus] = useState('connecting');
  const [error, setError] = useState<unknown>(null);

  useEffect(() => {
    let disposed = false;
    const term = new Terminal({
      cursorBlink: true, fontSize: 13,
      fontFamily: 'ui-monospace, SFMono-Regular, Menlo, Consolas, monospace',
      theme: { background: '#0f172a', foreground: '#e2e8f0' },
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    if (boxRef.current) {
      term.open(boxRef.current);
      fit.fit();
    }
    termRef.current = term;
    fitRef.current = fit;
    const onResize = () => {
      try { fit.fit(); } catch { /* ignore */ }
      const ws = wsRef.current;
      if (ws && ws.readyState === WebSocket.OPEN) {
        ws.send(JSON.stringify({ type: 'resize', cols: term.cols, rows: term.rows }));
      }
    };
    window.addEventListener('resize', onResize);
    async function connect() {
      try {
        const session = await api<{ session_id: string; ws_url: string }>(
          `/containers/${encodeURIComponent(containerId)}/exec`,
          { method: 'POST', body: JSON.stringify({ shell: '/bin/sh', cols: term.cols || 120, rows: term.rows || 32 }) },
        );
        if (disposed) return;
        sessionRef.current = session.session_id;
        const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
        const ws = new WebSocket(`${proto}//${location.host}${basePath}${session.ws_url}`);
        ws.binaryType = 'arraybuffer';
        wsRef.current = ws;
        ws.onopen = () => {
          setStatus('connected');
          ws.send(JSON.stringify({ type: 'resize', cols: term.cols, rows: term.rows }));
        };
        ws.onmessage = (ev) => {
          if (ev.data instanceof ArrayBuffer) term.write(new Uint8Array(ev.data));
          else if (typeof ev.data === 'string') {
            try {
              const msg = JSON.parse(ev.data);
              if (msg.type === 'exit') {
                term.writeln(`\r\n[exit: ${msg.reason || 'closed'}]`);
                setStatus('disconnected');
              }
            } catch { /* ignore */ }
          }
        };
        ws.onclose = () => setStatus('disconnected');
        ws.onerror = () => { setError(new Error('WebSocket connection error')); setStatus('disconnected'); };
        term.onData((data) => {
          if (ws.readyState === WebSocket.OPEN) ws.send(new TextEncoder().encode(data));
        });
      } catch (err) { setError(err); setStatus('error'); }
    }
    void connect();
    return () => {
      disposed = true;
      window.removeEventListener('resize', onResize);
      wsRef.current?.close();
      if (sessionRef.current) void api(`/terminal/sessions/${sessionRef.current}`, { method: 'DELETE' }).catch(() => undefined);
      term.dispose();
    };
  }, [containerId]);

  return (
    <Card title={`${t('containers.exec')} · ${containerId}`} actions={
      <div className="inline-form">
        <span className="muted">{status}</span>
        <button className="btn btn-sm" onClick={onClose}>{t('common.cancel')}</button>
      </div>
    }>
      <ErrorBox error={error} />
      <div className="terminal-wrap"><div ref={boxRef} className="terminal-box" /></div>
    </Card>
  );
}

export function ContainersPage() {
  const { t } = useApp();
  const [status, setStatus] = useState<ContainerStatus | null>(null);
  const [items, setItems] = useState<ContainerSummary[]>([]);
  const [images, setImages] = useState<ImageSummary[]>([]);
  const [networks, setNetworks] = useState<NetworkItem[]>([]);
  const [volumes, setVolumes] = useState<VolumeItem[]>([]);
  const [error, setError] = useState<unknown>(null);
  const [message, setMessage] = useState('');
  const [stats, setStats] = useState<ContainerStats | null>(null);
  const [detail, setDetail] = useState<Record<string, unknown> | null>(null);
  const [pullImage, setPullImage] = useState('');
  const [networkName, setNetworkName] = useState('');
  const [networkDriver, setNetworkDriver] = useState('bridge');
  const [volumeName, setVolumeName] = useState('');
  const [execTarget, setExecTarget] = useState<string | null>(null);
  const [daemon, setDaemon] = useState<DaemonConfigState | null>(null);
  const [daemonForm, setDaemonForm] = useState({ mirrors: '', log_max_size: '', log_max_file: '', live_restore: false, confirm: false });
  const [registryForm, setRegistryForm] = useState({ registry: '', username: '', password: '' });

  const load = useCallback(async () => {
    try {
      const st = await api<ContainerStatus>('/containers/status');
      setStatus(st);
      if (st.installed && st.running) {
        const [list, imgs, nets, vols] = await Promise.all([
          api<{ items: ContainerSummary[]; message?: string }>('/containers'),
          api<{ items: ImageSummary[]; message?: string }>('/images'),
          api<{ items: NetworkItem[]; message?: string }>('/networks'),
          api<{ items: VolumeItem[]; message?: string }>('/volumes'),
        ]);
        setItems(list.items || []);
        setImages(imgs.items || []);
        setNetworks(nets.items || []);
        setVolumes(vols.items || []);
      } else {
        setItems([]); setImages([]); setNetworks([]); setVolumes([]);
      }
      try {
        const dc = await api<DaemonConfigState>('/containers/daemon-config');
        setDaemon(dc);
        setDaemonForm({
          mirrors: (dc.config['registry-mirrors'] || []).join(', '),
          log_max_size: dc.config['log-opts']?.['max-size'] || '',
          log_max_file: dc.config['log-opts']?.['max-file'] || '',
          live_restore: Boolean(dc.config['live-restore']),
          confirm: false,
        });
      } catch { setDaemon(null); }
      setError(null);
    } catch (err) { setError(err); }
  }, []);
  const loadImages = useCallback(async () => {
    try {
      const res = await api<{ items: ImageSummary[] }>('/images');
      setImages(res.items || []);
    } catch (err) { setError(err); }
  }, []);
  useEffect(() => { void load(); }, [load]);

  async function action(id: string, act: string) {
    setError(null); setMessage('');
    try {
      await api(`/containers/${id}/actions`, { method: 'POST', body: JSON.stringify({ action: act }) });
      setMessage(`${act} ✓`);
      await load();
    } catch (err) { setError(err); }
  }

  async function removeContainer(c: ContainerSummary) {
    if (!(await confirmDialog({ message: `${t('containers.removeConfirm')} ${c.name || c.id}?`, danger: true }))) return;
    setError(null); setMessage('');
    try {
      await api(`/containers/${encodeURIComponent(c.id)}?confirm=true`, { method: 'DELETE' });
      setMessage(`${c.name || c.id} ${t('containers.removed')}`);
      await load();
    } catch (err) { setError(err); }
  }

  async function showStats(id: string) {
    setError(null);
    try { setStats(await api<ContainerStats>(`/containers/${encodeURIComponent(id)}/stats`)); }
    catch (err) { setError(err); }
  }

  async function showDetail(id: string) {
    setError(null);
    try { setDetail(await api<Record<string, unknown>>(`/containers/${encodeURIComponent(id)}`)); }
    catch (err) { setError(err); }
  }

  async function waitJob(jobId: string, label: string) {
    setMessage(`${label}: ${jobId.slice(0, 8)}`);
    for (let i = 0; i < 180; i++) {
      await new Promise((resolve) => window.setTimeout(resolve, 1000));
      try {
        const job = await api<{ status: string; message?: string | null }>(`/jobs/${jobId}`);
        if (['succeeded', 'failed', 'cancelled'].includes(job.status)) {
          setMessage(`${label}: ${job.status}${job.message ? ` · ${job.message}` : ''}`);
          break;
        }
      } catch (err) { setError(err); break; }
    }
    await load();
  }

  async function pull(e: FormEvent) {
    e.preventDefault();
    setError(null); setMessage('');
    try {
      const job = await api<{ id: string }>('/images/pull', { method: 'POST', body: JSON.stringify({ image: pullImage.trim() }) });
      setPullImage('');
      void waitJob(job.id, t('containers.pullImage'));
    } catch (err) { setError(err); }
  }

  async function removeImage(i: ImageSummary) {
    const ref = i.repository === '<none>' ? i.id : `${i.repository}:${i.tag}`;
    if (!(await confirmDialog({ message: `${t('containers.removeImageConfirm')} ${ref}?`, danger: true }))) return;
    setError(null); setMessage('');
    try {
      await api(`/images/${encodeURIComponent(ref)}?confirm=true`, { method: 'DELETE' });
      setMessage(`${ref} ${t('containers.removed')}`);
      await loadImages();
    } catch (err) { setError(err); }
  }

  async function pruneImages() {
    if (!(await confirmDialog({ message: t('containers.pruneConfirm'), danger: true }))) return;
    setError(null); setMessage('');
    try {
      const res = await api<{ output: string }>('/images/prune', { method: 'POST', body: JSON.stringify({ confirm: true }) });
      setMessage(`${t('containers.pruned')}: ${res.output || 'ok'}`);
      await loadImages();
    } catch (err) { setError(err); }
  }

  async function createNetwork(e: FormEvent) {
    e.preventDefault();
    setError(null); setMessage('');
    try {
      await api('/networks', { method: 'POST', body: JSON.stringify({ name: networkName.trim(), driver: networkDriver }) });
      setNetworkName('');
      setMessage(`${t('containers.networkCreated')}: ${networkName}`);
      await load();
    } catch (err) { setError(err); }
  }

  async function removeNetwork(n: NetworkItem) {
    if (!(await confirmDialog({ message: `${t('containers.removeNetworkConfirm')} ${n.name}?`, danger: true }))) return;
    setError(null); setMessage('');
    try {
      await api(`/networks/${encodeURIComponent(n.id)}?confirm=true`, { method: 'DELETE' });
      await load();
    } catch (err) { setError(err); }
  }

  async function createVolume(e: FormEvent) {
    e.preventDefault();
    setError(null); setMessage('');
    try {
      await api('/volumes', { method: 'POST', body: JSON.stringify({ name: volumeName.trim() }) });
      setMessage(`${t('containers.volumeCreated')}: ${volumeName}`);
      setVolumeName('');
      await load();
    } catch (err) { setError(err); }
  }

  async function removeVolume(v: VolumeItem) {
    if (!(await confirmDialog({ message: `${t('containers.removeVolumeConfirm')} ${v.name}?`, danger: true }))) return;
    setError(null); setMessage('');
    try {
      await api(`/volumes/${encodeURIComponent(v.name)}?confirm=true`, { method: 'DELETE' });
      await load();
    } catch (err) { setError(err); }
  }

  async function applyDaemon(e: FormEvent) {
    e.preventDefault();
    setError(null); setMessage('');
    try {
      const mirrors = daemonForm.mirrors.split(/[\s,]+/).map((x) => x.trim()).filter(Boolean);
      const body: Record<string, unknown> = { confirm: daemonForm.confirm, registry_mirrors: mirrors };
      if (daemonForm.log_max_size.trim()) body.log_max_size = daemonForm.log_max_size.trim();
      if (daemonForm.log_max_file.trim()) body.log_max_file = Number(daemonForm.log_max_file);
      body.live_restore = daemonForm.live_restore;
      const res = await api<{ config: unknown }>('/containers/daemon-config', { method: 'POST', body: JSON.stringify(body) });
      setMessage(`${t('containers.daemonApplied')}: ${JSON.stringify(res.config)}`);
      await load();
    } catch (err) { setError(err); }
  }

  async function registryLogin(e: FormEvent) {
    e.preventDefault();
    setError(null); setMessage('');
    try {
      await api('/containers/registries/login', {
        method: 'POST',
        body: JSON.stringify({ registry: registryForm.registry.trim(), username: registryForm.username.trim(), password: registryForm.password }),
      });
      setMessage(`${t('containers.registryLoggedIn')}: ${registryForm.registry}`);
      setRegistryForm({ registry: registryForm.registry, username: '', password: '' });
    } catch (err) { setError(err); }
  }

  async function registryLogout(registry: string) {
    setError(null); setMessage('');
    try {
      await api('/containers/registries/logout', { method: 'POST', body: JSON.stringify({ registry }) });
      setMessage(`${t('containers.registryLoggedOut')}: ${registry}`);
    } catch (err) { setError(err); }
  }

  return (
    <>
      <PageHeader title={t('containers.title')} actions={<button className="btn" onClick={() => void load()}>{t('common.refresh')}</button>} />
      <ErrorBox error={error} />
      {message && <div className="alert alert-info">{message}</div>}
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
        <Table head={[t('common.name'), 'Image', t('common.status'), t('common.actions')]}>
          {items.length === 0 && <tr><td colSpan={4}><Empty /></td></tr>}
          {items.map((c) => (
            <tr key={c.id}>
              <td>{c.name}<div className="muted small mono">{c.id}</div></td>
              <td className="mono">{c.image}</td>
              <td>{c.state} ({c.status})</td>
              <td className="row-actions">
                <button className="btn btn-sm" onClick={() => void action(c.id, 'start')}>{t('containers.start')}</button>
                <button className="btn btn-sm" onClick={() => void action(c.id, 'restart')}>{t('containers.restart')}</button>
                <button className="btn btn-sm" onClick={() => void action(c.id, 'stop')}>{t('containers.stop')}</button>
                <button className="btn btn-sm" onClick={() => void showStats(c.id)}>{t('containers.stats')}</button>
                <button className="btn btn-sm" onClick={() => void showDetail(c.id)}>{t('common.detail')}</button>
                <button className="btn btn-sm btn-primary" onClick={() => setExecTarget(c.id)}>{t('containers.exec')}</button>
                <button className="btn btn-sm btn-danger" onClick={() => void removeContainer(c)}>{t('common.delete')}</button>
              </td>
            </tr>
          ))}
        </Table>
        {stats && (
          <div className="alert alert-info">
            <strong>{t('containers.stats')}:</strong> {stats.name || stats.id} · CPU {stats.cpu_percent} · Mem {stats.memory_usage} ({stats.memory_percent}) · Net {stats.network_io} · Block {stats.block_io} · PIDs {stats.pids}
            <button className="btn btn-sm" onClick={() => setStats(null)}>{t('common.cancel')}</button>
          </div>
        )}
        {detail && (
          <details open>
            <summary>{t('common.detail')}</summary>
            <pre className="log-view">{JSON.stringify(detail, null, 2)}</pre>
          </details>
        )}
      </Card>
      {execTarget && <ContainerExecPanel containerId={execTarget} onClose={() => setExecTarget(null)} />}
      <Card title={t('containers.images')} actions={<button className="btn btn-sm" onClick={() => void loadImages()}>{t('common.refresh')}</button>}>
        <form className="inline-form" onSubmit={pull}>
          <input placeholder="nginx:1.25-alpine" value={pullImage} onChange={(e) => setPullImage(e.target.value)} required />
          <button className="btn btn-primary btn-sm">{t('containers.pullImage')}</button>
          <button type="button" className="btn btn-sm" onClick={() => void pruneImages()}>{t('containers.pruneImages')}</button>
        </form>
        <Table head={['Repository', 'Tag', 'ID', 'Size', '']}>
          {images.length === 0 && <tr><td colSpan={5}><Empty /></td></tr>}
          {images.map((i) => (
            <tr key={`${i.id}-${i.tag}-${i.repository}`}>
              <td>{i.repository}</td><td>{i.tag}</td><td className="mono">{i.id}</td><td>{i.size}</td>
              <td><button className="btn btn-sm btn-danger" onClick={() => void removeImage(i)}>{t('common.delete')}</button></td>
            </tr>
          ))}
        </Table>
      </Card>
      <Card title={t('containers.networks')}>
        <form className="inline-form" onSubmit={createNetwork}>
          <input placeholder={t('common.name')} value={networkName} onChange={(e) => setNetworkName(e.target.value)} required />
          <select value={networkDriver} onChange={(e) => setNetworkDriver(e.target.value)}>
            <option value="bridge">bridge</option><option value="overlay">overlay</option>
            <option value="macvlan">macvlan</option><option value="ipvlan">ipvlan</option>
          </select>
          <button className="btn btn-primary btn-sm">{t('containers.createNetwork')}</button>
        </form>
        <Table head={[t('common.name'), 'Driver', 'Scope', '']}>
          {networks.length === 0 && <tr><td colSpan={4}><Empty /></td></tr>}
          {networks.map((n) => (
            <tr key={n.id}>
              <td>{n.name}{n.builtin && <span className="badge">builtin</span>}</td><td>{n.driver}</td><td>{n.scope}</td>
              <td>{!n.builtin && <button className="btn btn-sm btn-danger" onClick={() => void removeNetwork(n)}>{t('common.delete')}</button>}</td>
            </tr>
          ))}
        </Table>
      </Card>
      <Card title={t('containers.volumes')}>
        <form className="inline-form" onSubmit={createVolume}>
          <input placeholder={t('common.name')} value={volumeName} onChange={(e) => setVolumeName(e.target.value)} required />
          <button className="btn btn-primary btn-sm">{t('containers.createVolume')}</button>
        </form>
        <Table head={[t('common.name'), 'Driver', 'Scope', '']}>
          {volumes.length === 0 && <tr><td colSpan={4}><Empty /></td></tr>}
          {volumes.map((v) => (
            <tr key={v.name}>
              <td>{v.name}</td><td>{v.driver}</td><td>{v.scope}</td>
              <td><button className="btn btn-sm btn-danger" onClick={() => void removeVolume(v)}>{t('common.delete')}</button></td>
            </tr>
          ))}
        </Table>
      </Card>
      <Card title={t('containers.daemonConfig')}>
        {daemon && <div className="muted small">{t('containers.daemonConfigHint')}</div>}
        <form className="form-grid" onSubmit={applyDaemon}>
          <label>{t('containers.registryMirrors')}<input placeholder="https://mirror.example.com" value={daemonForm.mirrors} onChange={(e) => setDaemonForm({ ...daemonForm, mirrors: e.target.value })} /></label>
          <label>{t('containers.logMaxSize')}<input placeholder="10m" value={daemonForm.log_max_size} onChange={(e) => setDaemonForm({ ...daemonForm, log_max_size: e.target.value })} /></label>
          <label>{t('containers.logMaxFile')}<input type="number" min={1} max={100} value={daemonForm.log_max_file} onChange={(e) => setDaemonForm({ ...daemonForm, log_max_file: e.target.value })} /></label>
          <label className="checkbox"><input type="checkbox" checked={daemonForm.live_restore} onChange={(e) => setDaemonForm({ ...daemonForm, live_restore: e.target.checked })} /> live-restore</label>
          <label className="checkbox"><input type="checkbox" checked={daemonForm.confirm} onChange={(e) => setDaemonForm({ ...daemonForm, confirm: e.target.checked })} /> {t('containers.confirmRestartDocker')}</label>
          <div><button className="btn btn-primary">{t('containers.applyDaemonConfig')}</button></div>
        </form>
      </Card>
      <Card title={t('containers.registryLogin')}>
        <form className="form-grid" onSubmit={registryLogin}>
          <label>{t('containers.registry')}<input placeholder="registry.example.com" value={registryForm.registry} onChange={(e) => setRegistryForm({ ...registryForm, registry: e.target.value })} required /></label>
          <label>{t('databases.username')}<input value={registryForm.username} onChange={(e) => setRegistryForm({ ...registryForm, username: e.target.value })} required /></label>
          <label>{t('databases.adminPassword')}<input type="password" autoComplete="new-password" value={registryForm.password} onChange={(e) => setRegistryForm({ ...registryForm, password: e.target.value })} required /></label>
          <div><button className="btn btn-primary">{t('containers.login')}</button></div>
        </form>
        <div className="inline-form">
          <input placeholder={t('containers.registry')} value={registryForm.registry} onChange={(e) => setRegistryForm({ ...registryForm, registry: e.target.value })} />
          <button className="btn btn-sm" onClick={() => void registryLogout(registryForm.registry.trim())} disabled={!registryForm.registry.trim()}>{t('containers.logout')}</button>
        </div>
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
  icon_path?: string | null; latest_snapshot_id?: string | null;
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

function signatureTone(status: string): 'ok' | 'warn' | 'danger' | 'default' {
  if (status === 'verified') return 'ok';
  if (status === 'unsigned') return 'warn';
  if (status === 'invalid') return 'danger';
  return 'default';
}

function trustTone(mode: string): 'ok' | 'warn' | 'default' {
  if (mode === 'pinned_key') return 'ok';
  if (mode === 'allow_unsigned') return 'warn';
  return 'default';
}

function CatalogIcon({ item }: { item: CatalogItem }) {
  const [failed, setFailed] = useState(false);
  const src = item.latest_snapshot_id && item.icon_path
    ? apiUrl(`/app-store/snapshots/${encodeURIComponent(item.latest_snapshot_id)}/apps/${encodeURIComponent(item.id)}/${encodeURIComponent(item.latest_version)}/icon`)
    : '';
  if (!src || failed) {
    return <span className="app-icon app-icon-fallback" aria-hidden="true">{item.name.slice(0, 1).toUpperCase()}</span>;
  }
  return <img className="app-icon" src={src} alt="" loading="lazy" onError={() => setFailed(true)} />;
}

export function AppsPage() {
  const { t } = useApp();
  interface Source {
    id: string; name: string; kind: string; url: string; ref?: string | null; trust_mode: string;
    pinned_fingerprint?: string | null; pending_fingerprint?: string | null; enabled: boolean; auto_sync: boolean; has_auth?: boolean;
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
  const [sourceForm, setSourceForm] = useState({ name: '', url: '', ref: 'main', trust_mode: 'tofu', pinned_fingerprint: '', auto_sync: false, auth_username: '', auth_password: '' });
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
      const addBody: Record<string, unknown> = {
        name: sourceForm.name, url: sourceForm.url, ref: sourceForm.ref || null,
        trust_mode: sourceForm.trust_mode, pinned_fingerprint: sourceForm.pinned_fingerprint || null,
        auto_sync: sourceForm.auto_sync,
      };
      if (sourceForm.auth_username || sourceForm.auth_password) {
        addBody.auth_username = sourceForm.auth_username;
        addBody.auth_password = sourceForm.auth_password;
      }
      await api('/app-store/sources', {
        method: 'POST',
        body: JSON.stringify(addBody),
      });
      setSourceForm({ name: '', url: '', ref: 'main', trust_mode: 'tofu', pinned_fingerprint: '', auto_sync: false, auth_username: '', auth_password: '' });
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
    if (!(await confirmDialog({ message: `${t('apps.trustConfirm')}\n${s.pending_fingerprint}`, danger: true }))) return;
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

  async function setSourceAuth(s: Source) {
    const username = await promptDialog({
      message: `${t('apps.setAuth')} · ${s.name}`,
      label: t('apps.authUsername'),
      title: t('apps.setAuth'),
    });
    if (username === null) return;
    const password = await promptDialog({
      message: `${t('apps.setAuth')} · ${s.name}`,
      label: t('apps.authPassword'),
      title: t('apps.setAuth'),
      inputType: 'password',
    });
    if (password === null) return;
    setError(null); setNotice('');
    try {
      await api(`/app-store/sources/${s.id}`, {
        method: 'PATCH',
        body: JSON.stringify({ auth_username: username, auth_password: password }),
      });
      setNotice(t('apps.authUpdated'));
      void load();
    } catch (err) { setError(err); }
  }

  async function clearSourceAuth(s: Source) {
    if (!(await confirmDialog({ message: t('apps.clearAuthConfirm'), danger: true }))) return;
    setError(null); setNotice('');
    try {
      await api(`/app-store/sources/${s.id}`, { method: 'PATCH', body: JSON.stringify({ clear_auth: true }) });
      setNotice(t('apps.authCleared'));
      void load();
    } catch (err) { setError(err); }
  }

  async function deleteSource(s: Source) {
    if (!(await confirmDialog({ message: `${t('apps.deleteSourceConfirm')} ${s.name}?`, danger: true }))) return;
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
    if (!(await confirmDialog({ message: `${t('apps.uninstallConfirm')} ${stack.name}?`, danger: true }))) return;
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
          <input placeholder={t('apps.authUsername')} value={sourceForm.auth_username} onChange={(e) => setSourceForm({ ...sourceForm, auth_username: e.target.value })} autoComplete="off" />
          <input type="password" placeholder={t('apps.authPassword')} value={sourceForm.auth_password} onChange={(e) => setSourceForm({ ...sourceForm, auth_password: e.target.value })} autoComplete="new-password" />
          <label className="checkbox"><input type="checkbox" checked={sourceForm.auto_sync} onChange={(e) => setSourceForm({ ...sourceForm, auto_sync: e.target.checked })} /> auto</label>
          <button className="btn btn-primary">{t('apps.addSource')}</button>
        </form>
        <Table head={[t('common.name'), t('apps.trust'), t('common.status'), t('common.time'), t('apps.lastError'), '']}>
          {sources.length === 0 && <tr><td colSpan={6}><Empty /></td></tr>}
          {sources.map((s) => (
            <tr key={s.id}>
              <td>
                {s.name} <span className="badge">{s.kind}</span>{s.has_auth && <span className="badge">{t('apps.authConfigured')}</span>}
                <div className="muted small mono">{s.url}{s.ref ? `#${s.ref}` : ''}</div>
              </td>
              <td>
                <Badge tone={trustTone(s.trust_mode)}>{s.trust_mode}</Badge>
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
                {s.snapshot && <div className="muted small"><Badge tone={signatureTone(s.snapshot.signature_status)}>{s.snapshot.signature_status}</Badge> {s.snapshot.commit.slice(0, 8)}</div>}
              </td>
              <td>{s.last_sync_at ? formatTs(s.last_sync_at) : '-'}</td>
              <td className="muted small">{s.last_error || '-'}</td>
              <td className="row-actions">
                <button className="btn btn-sm btn-primary" onClick={() => void syncSource(s)} disabled={!s.enabled}>{t('apps.sync')}</button>
                <button className="btn btn-sm" onClick={() => void toggleSource(s)}>{s.enabled ? t('alerts.disable') : t('alerts.enable')}</button>
                {s.kind !== 'official' && <button className="btn btn-sm" onClick={() => void setSourceAuth(s)}>{t('apps.setAuth')}</button>}
                {s.kind !== 'official' && s.has_auth && <button className="btn btn-sm" onClick={() => void clearSourceAuth(s)}>{t('apps.clearAuth')}</button>}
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
            {catalog.map((item) => {
              const tone = signatureTone(item.signature_status);
              return (
                <button
                  type="button"
                  className={`tile tile-button tile-risk-${tone}`}
                  key={`${item.source_id}/${item.id}`}
                  onClick={() => void openDetail(item)}
                  aria-label={`${item.name} v${item.latest_version}`}
                >
                  <div className="tile-app-head">
                    <CatalogIcon item={item} />
                    <div className="tile-app-title">
                      <strong>{item.name}</strong>
                      <div className="tag-list">
                        <Badge>{item.categories[0] || 'app'}</Badge>
                        <Badge tone={tone}>{item.signature_status}</Badge>
                        {item.deprecated && <Badge tone="danger">deprecated</Badge>}
                      </div>
                    </div>
                  </div>
                  <div className="muted small">{item.source_name} · v{item.latest_version}</div>
                  <p>{item.summary || '-'}</p>
                </button>
              );
            })}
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
