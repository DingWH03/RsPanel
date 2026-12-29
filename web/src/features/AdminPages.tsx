import { useCallback, useEffect, useState, type FormEvent } from 'react';
import { api } from '../api/client';
import { useApp } from '../app/context';
import { Card, Empty, ErrorBox, PageHeader, Table } from '../components/ui';
import { formatTs } from '../lib/format';

interface UserDto { id: string; username: string; display_name: string; email?: string | null; status: string; totp_enabled: boolean; last_login_at?: number | null; created_at: number; roles: string[] }
interface RoleDto { id: string; name: string; description: string; built_in: boolean; permissions: string[] }

export function UsersPage() {
  const { t } = useApp();
  const [users, setUsers] = useState<UserDto[]>([]);
  const [roles, setRoles] = useState<RoleDto[]>([]);
  const [error, setError] = useState<unknown>(null);
  const [message, setMessage] = useState('');
  const [form, setForm] = useState({ username: '', display_name: '', password: '', role: 'viewer' });

  const load = useCallback(async () => {
    try {
      const [u, r] = await Promise.all([
        api<{ items: UserDto[] }>('/users'),
        api<{ items: RoleDto[] }>('/roles'),
      ]);
      setUsers(u.items); setRoles(r.items); setError(null);
    } catch (err) { setError(err); }
  }, []);
  useEffect(() => { void load(); }, [load]);

  async function create(e: FormEvent) {
    e.preventDefault(); setError(null); setMessage('');
    try {
      const role = roles.find((r) => r.name === form.role);
      await api('/users', {
        method: 'POST',
        body: JSON.stringify({
          username: form.username, display_name: form.display_name || null,
          password: form.password, role_ids: [role?.id ?? form.role],
        }),
      });
      setMessage(`${form.username} ✓`);
      setForm({ username: '', display_name: '', password: '', role: 'viewer' });
      void load();
    } catch (err) { setError(err); }
  }

  async function toggle(u: UserDto) {
    try {
      await api(`/users/${u.id}`, { method: 'PATCH', body: JSON.stringify({ status: u.status === 'active' ? 'disabled' : 'active' }) });
      void load();
    } catch (err) { setError(err); }
  }

  async function resetPassword(id: string) {
    if (!window.confirm('Reset password for this user?')) return;
    try {
      const res = await api<{ password: string }>(`/users/${id}/reset-password`, { method: 'POST', body: JSON.stringify({}) });
      setMessage(`New password: ${res.password}`);
    } catch (err) { setError(err); }
  }

  return (
    <>
      <PageHeader title={t('users.title')} actions={<button className="btn" onClick={() => void load()}>{t('common.refresh')}</button>} />
      <ErrorBox error={error} />
      {message && <div className="alert alert-ok">{message}</div>}
      <Card title={t('users.create')}>
        <form className="form-grid" onSubmit={create}>
          <label>{t('auth.username')}<input value={form.username} onChange={(e) => setForm({ ...form, username: e.target.value })} required /></label>
          <label>Display name<input value={form.display_name} onChange={(e) => setForm({ ...form, display_name: e.target.value })} /></label>
          <label>{t('auth.password')}<input type="password" value={form.password} onChange={(e) => setForm({ ...form, password: e.target.value })} required minLength={10} /></label>
          <label>{t('users.roles')}
            <select value={form.role} onChange={(e) => setForm({ ...form, role: e.target.value })}>
              {roles.map((r) => <option key={r.id} value={r.name}>{r.name}</option>)}
            </select>
          </label>
          <div><button className="btn btn-primary">{t('users.create')}</button></div>
        </form>
      </Card>
      <Card>
        <Table head={[t('auth.username'), 'Display', 'Email', t('common.status'), 'Roles', 'Last login', '']}>
          {users.length === 0 && <tr><td colSpan={7}><Empty /></td></tr>}
          {users.map((u) => (
            <tr key={u.id}>
              <td>{u.username}</td><td>{u.display_name}</td><td>{u.email || '-'}</td>
              <td>{u.status === 'active' ? t('users.statusActive') : t('users.statusDisabled')}</td>
              <td>{u.roles.join(', ')}</td><td>{formatTs(u.last_login_at)}</td>
              <td className="row-actions">
                <button className="btn btn-sm" onClick={() => void toggle(u)}>{u.status === 'active' ? t('users.statusDisabled') : t('users.statusActive')}</button>
                <button className="btn btn-sm" onClick={() => void resetPassword(u.id)}>{t('users.resetPassword')}</button>
              </td>
            </tr>
          ))}
        </Table>
      </Card>
      <Card title={t('users.roles')}>
        <Table head={[t('common.name'), 'Description', 'Built-in', 'Permissions']}>
          {roles.map((r) => <tr key={r.id}><td>{r.name}</td><td>{r.description}</td><td>{r.built_in ? 'yes' : 'no'}</td><td className="mono small">{r.permissions.join(', ')}</td></tr>)}
        </Table>
      </Card>
    </>
  );
}

interface Settings { site_name: string; language: string; audit_days: number; job_days: number; job_log_days: number; metric_1m_days: number; metric_5m_days: number }

export function SettingsPage() {
  const { t } = useApp();
  const [settings, setSettings] = useState<Settings | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [message, setMessage] = useState('');

  const load = useCallback(async () => {
    try { setSettings(await api<Settings>('/settings')); setError(null); } catch (err) { setError(err); }
  }, []);
  useEffect(() => { void load(); }, [load]);

  async function save(e: FormEvent) {
    e.preventDefault();
    if (!settings) return;
    setError(null); setMessage('');
    try {
      setSettings(await api<Settings>('/settings', { method: 'PATCH', body: JSON.stringify(settings) }));
      setMessage(t('common.success'));
    } catch (err) { setError(err); }
  }

  return (
    <>
      <PageHeader title={t('settings.title')} />
      <ErrorBox error={error} />
      {message && <div className="alert alert-ok">{message}</div>}
      {settings && (
        <Card>
          <form className="form-grid" onSubmit={save}>
            <label>{t('settings.siteName')}<input value={settings.site_name} onChange={(e) => setSettings({ ...settings, site_name: e.target.value })} /></label>
            <label>{t('common.language')}
              <select value={settings.language} onChange={(e) => setSettings({ ...settings, language: e.target.value })}>
                <option value="zh-CN">中文</option><option value="en">English</option>
              </select>
            </label>
            <label>Audit days<input type="number" value={settings.audit_days} onChange={(e) => setSettings({ ...settings, audit_days: Number(e.target.value) })} /></label>
            <label>Job days<input type="number" value={settings.job_days} onChange={(e) => setSettings({ ...settings, job_days: Number(e.target.value) })} /></label>
            <label>Job log days<input type="number" value={settings.job_log_days} onChange={(e) => setSettings({ ...settings, job_log_days: Number(e.target.value) })} /></label>
            <label>Metric 1m days<input type="number" value={settings.metric_1m_days} onChange={(e) => setSettings({ ...settings, metric_1m_days: Number(e.target.value) })} /></label>
            <label>Metric 5m days<input type="number" value={settings.metric_5m_days} onChange={(e) => setSettings({ ...settings, metric_5m_days: Number(e.target.value) })} /></label>
            <div><button className="btn btn-primary">{t('common.save')}</button></div>
          </form>
        </Card>
      )}
    </>
  );
}

export function ProfilePage() {
  const { t, me } = useApp();
  if (!me) return null;
  return (
    <>
      <PageHeader title={t('profile.title')} />
      <Card title={me.user.username}>
        <div className="kv">
          <span>Display name</span><strong>{me.user.display_name}</strong>
          <span>Email</span><strong>{me.user.email || '-'}</strong>
          <span>{t('common.status')}</span><strong>{me.user.status}</strong>
          <span>TOTP</span><strong>{me.user.totp_enabled ? 'enabled' : 'disabled'}</strong>
          <span>{t('profile.roles')}</span><strong>{me.roles.map((r) => r.role_name).join(', ')}</strong>
        </div>
        <h3>{t('profile.permissions')}</h3>
        <div className="tag-list">{me.permissions.map((p) => <span className="badge" key={p}>{p}</span>)}</div>
      </Card>
    </>
  );
}
