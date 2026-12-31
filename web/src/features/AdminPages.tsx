import { useCallback, useEffect, useState, type FormEvent } from 'react';
import { api, apiUrl, refreshCsrf } from '../api/client';
import { useApp } from '../app/context';
import { Card, Empty, ErrorBox, PageHeader, Table } from '../components/ui';
import { formatDuration, formatTs, hasPermission } from '../lib/format';
import { confirmDialog } from '../components/confirm';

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
    if (!(await confirmDialog({ message: 'Reset password for this user?', danger: true }))) return;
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

interface Settings { site_name: string; language: string; security_entrance: string; audit_days: number; job_days: number; job_log_days: number; metric_1m_days: number; metric_5m_days: number }

interface OpsInfo {
  version: string;
  bind: string;
  public_url: string;
  trusted_proxies: string[];
  database_backend: string;
  logging_dir: string;
  log_retention_days: number;
  backup: { format: string; endpoint: string; sqlite_supported: boolean; includes_master_key: boolean };
}

interface UpgradeInfo {
  current_version: string;
  latest_version: string | null;
  update_available: boolean | null;
  online_check: boolean;
  release_url: string;
  backup_recommended: boolean;
  upgrade_steps: string[];
}

interface ToolboxInfo {
  host_id: string; hostname: string; os: string; kernel: string; uptime_secs: number;
  timezone: string; reboot_required: boolean; journal_disk_usage?: string | null;
  journalctl_available: boolean; docker_cli_available: boolean;
  package_manager?: { manager: string; os_id: string; os_pretty_name: string; available: boolean };
}
interface UpdatesInfo {
  manager: string; available: boolean; count: number; packages: string[]; truncated?: boolean; message?: string;
}

export function SettingsPage() {
  const { t, me } = useApp();
  const [settings, setSettings] = useState<Settings | null>(null);
  const [opsInfo, setOpsInfo] = useState<OpsInfo | null>(null);
  const [upgradeInfo, setUpgradeInfo] = useState<UpgradeInfo | null>(null);
  const [toolbox, setToolbox] = useState<ToolboxInfo | null>(null);
  const [updates, setUpdates] = useState<UpdatesInfo | null>(null);
  const [toolboxMessage, setToolboxMessage] = useState('');
  const [toolboxBusy, setToolboxBusy] = useState(false);
  const [timezone, setTimezone] = useState('');
  const [timezoneConfirm, setTimezoneConfirm] = useState(false);
  const [journalDays, setJournalDays] = useState('7');
  const [journalConfirm, setJournalConfirm] = useState(false);
  const [pruneKind, setPruneKind] = useState('containers');
  const [pruneConfirm, setPruneConfirm] = useState(false);
  const [backupBusy, setBackupBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [message, setMessage] = useState('');
  const canManageHost = hasPermission(me?.permissions ?? [], 'host:manage');

  const refreshToolbox = useCallback(async () => {
    try {
      const tb = await api<ToolboxInfo>('/hosts/local/system/toolbox');
      setToolbox(tb);
    } catch {
      setToolbox(null);
    }
  }, []);

  const load = useCallback(async () => {
    try {
      const [s, ops, up, tb] = await Promise.all([
        api<Settings>('/settings'),
        api<OpsInfo>('/system/ops-info').catch(() => null),
        api<UpgradeInfo>('/system/upgrade-info').catch(() => null),
        api<ToolboxInfo>('/hosts/local/system/toolbox').catch(() => null),
      ]);
      setSettings(s);
      setOpsInfo(ops);
      setUpgradeInfo(up);
      setToolbox(tb);
      if (tb) setTimezone(tb.timezone);
      setError(null);
    } catch (err) { setError(err); }
  }, []);
  useEffect(() => { void load(); }, [load]);

  async function saveTimezone(e: FormEvent) {
    e.preventDefault();
    setError(null); setToolboxMessage(''); setToolboxBusy(true);
    try {
      const res = await api<{ timezone_now?: string }>('/hosts/local/system/timezone', {
        method: 'POST', body: JSON.stringify({ timezone: timezone.trim(), confirm: timezoneConfirm }),
      });
      setToolboxMessage(`${t('settings.timezoneApplied')}: ${res.timezone_now || timezone.trim()}`);
      setTimezoneConfirm(false);
      await refreshToolbox();
    } catch (err) { setError(err); } finally { setToolboxBusy(false); }
  }

  async function vacuumJournal(e: FormEvent) {
    e.preventDefault();
    setError(null); setToolboxMessage(''); setToolboxBusy(true);
    try {
      const res = await api<{ output?: string }>('/hosts/local/system/journal/vacuum', {
        method: 'POST', body: JSON.stringify({ days: Number(journalDays), confirm: journalConfirm }),
      });
      setToolboxMessage(`${t('settings.journalVacuumed')}: ${res.output || 'ok'}`);
      setJournalConfirm(false);
      await refreshToolbox();
    } catch (err) { setError(err); } finally { setToolboxBusy(false); }
  }

  async function pruneDocker(e: FormEvent) {
    e.preventDefault();
    setError(null); setToolboxMessage(''); setToolboxBusy(true);
    try {
      const res = await api<{ output?: string }>('/hosts/local/system/docker/prune', {
        method: 'POST', body: JSON.stringify({ kind: pruneKind, confirm: pruneConfirm }),
      });
      setToolboxMessage(`${t('settings.dockerPruned')} (${pruneKind}): ${res.output || 'ok'}`);
      setPruneConfirm(false);
      await refreshToolbox();
    } catch (err) { setError(err); } finally { setToolboxBusy(false); }
  }

  async function checkUpdates() {
    setError(null); setToolboxMessage(''); setToolboxBusy(true);
    try {
      const res = await api<UpdatesInfo>('/hosts/local/system/updates');
      setUpdates(res);
    } catch (err) { setError(err); } finally { setToolboxBusy(false); }
  }

  async function downloadBackup() {
    setError(null);
    setMessage('');
    setBackupBusy(true);
    try {
      const csrf = await refreshCsrf();
      const resp = await fetch(apiUrl('/system/backup/export'), {
        method: 'POST',
        credentials: 'include',
        headers: { 'X-Rspanel-CSRF': csrf },
      });
      if (!resp.ok) throw new Error(`${resp.status} ${resp.statusText}`);
      const blob = await resp.blob();
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      const cd = resp.headers.get('content-disposition') || '';
      const match = cd.match(/filename="([^"]+)"/);
      a.href = url;
      a.download = match?.[1] || 'rspanel-backup.tar.gz';
      a.click();
      URL.revokeObjectURL(url);
      setMessage(t('settings.backupDone'));
    } catch (err) {
      setError(err);
    } finally {
      setBackupBusy(false);
    }
  }

  async function save(e: FormEvent) {
    e.preventDefault();
    if (!settings) return;
    setError(null); setMessage('');
    try {
      const previousEntrance = settings.security_entrance || '';
      const updated = await api<Settings>('/settings', { method: 'PATCH', body: JSON.stringify(settings) });
      setSettings(updated);
      if ((updated.security_entrance || '') !== previousEntrance) {
        window.location.href = `${updated.security_entrance ? `/${updated.security_entrance}` : ''}/settings`;
        return;
      }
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
            <label>{t('settings.securityEntrance')}
              <input value={settings.security_entrance || ''} onChange={(e) => setSettings({ ...settings, security_entrance: e.target.value })} placeholder={t('settings.securityEntrancePlaceholder')} />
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
      <Card title={t('settings.opsTitle')}>
        {opsInfo ? (
          <div className="kv">
            <span>{t('settings.version')}</span><strong>{opsInfo.version}</strong>
            <span>Bind</span><strong>{opsInfo.bind}</strong>
            <span>Public URL</span><strong>{opsInfo.public_url}</strong>
            <span>Trusted proxies</span><strong>{opsInfo.trusted_proxies.length ? opsInfo.trusted_proxies.join(', ') : '-'}</strong>
            <span>{t('settings.databaseBackend')}</span><strong>{opsInfo.database_backend}</strong>
            <span>{t('settings.loggingDir')}</span><strong className="mono">{opsInfo.logging_dir}</strong>
            <span>{t('settings.logRetention')}</span><strong>{opsInfo.log_retention_days} {t('settings.days')}</strong>
          </div>
        ) : <div className="muted">{t('common.empty')}</div>}
      </Card>
      <Card title={t('settings.toolboxTitle')} actions={<button className="btn btn-sm" onClick={() => void refreshToolbox()}>{t('common.refresh')}</button>}>
        {toolboxMessage && <div className="alert alert-ok">{toolboxMessage}</div>}
        {toolbox ? (
          <div className="kv">
            <span>{t('common.host')}</span><strong>{toolbox.hostname}</strong>
            <span>OS</span><strong>{toolbox.os} · {toolbox.kernel}</strong>
            <span>{t('dashboard.uptime')}</span><strong>{formatDuration(toolbox.uptime_secs)}</strong>
            <span>{t('settings.timezone')}</span><strong>{toolbox.timezone}</strong>
            <span>{t('settings.packageManager')}</span><strong>{toolbox.package_manager?.manager || '-'} {toolbox.package_manager?.os_pretty_name ? `· ${toolbox.package_manager.os_pretty_name}` : ''}</strong>
            <span>{t('settings.journalUsage')}</span><strong>{toolbox.journal_disk_usage || '-'}</strong>
            <span>{t('settings.rebootRequired')}</span><strong>{toolbox.reboot_required ? `⚠ ${t('settings.rebootRequiredYes')}` : t('settings.rebootRequiredNo')}</strong>
          </div>
        ) : <div className="muted">{t('settings.toolboxUnavailable')}</div>}
        <div className="form-grid" style={{ marginTop: 14 }}>
          <form className="stack-form" onSubmit={saveTimezone}>
            <label className="field">{t('settings.timezone')}
              <input value={timezone} onChange={(e) => setTimezone(e.target.value)} placeholder="Asia/Shanghai" required />
            </label>
            <label className="checkbox"><input type="checkbox" checked={timezoneConfirm} onChange={(e) => setTimezoneConfirm(e.target.checked)} /> {t('settings.confirmChange')}</label>
            <div><button className="btn btn-primary btn-sm" disabled={!canManageHost || toolboxBusy || !timezoneConfirm}>{t('settings.applyTimezone')}</button></div>
          </form>
          <form className="stack-form" onSubmit={vacuumJournal}>
            <label className="field">{t('settings.journalDays')}
              <input type="number" min={1} max={365} value={journalDays} onChange={(e) => setJournalDays(e.target.value)} />
            </label>
            <label className="checkbox"><input type="checkbox" checked={journalConfirm} onChange={(e) => setJournalConfirm(e.target.checked)} /> {t('settings.confirmCleanup')}</label>
            <div><button className="btn btn-primary btn-sm" disabled={!canManageHost || toolboxBusy || !journalConfirm}>{t('settings.vacuumJournal')}</button></div>
          </form>
          <form className="stack-form" onSubmit={pruneDocker}>
            <label className="field">{t('settings.pruneCategory')}
              <select value={pruneKind} onChange={(e) => setPruneKind(e.target.value)}>
                <option value="containers">containers</option>
                <option value="images">images</option>
                <option value="volumes">volumes</option>
                <option value="networks">networks</option>
              </select>
            </label>
            <label className="checkbox"><input type="checkbox" checked={pruneConfirm} onChange={(e) => setPruneConfirm(e.target.checked)} /> {t('settings.confirmCleanup')}</label>
            <div><button className="btn btn-primary btn-sm" disabled={!canManageHost || toolboxBusy || !pruneConfirm}>{t('settings.pruneDocker')}</button></div>
          </form>
        </div>
        <div className="inline-form" style={{ marginTop: 10 }}>
          <button type="button" className="btn btn-sm" onClick={() => void checkUpdates()} disabled={toolboxBusy}>{t('settings.checkUpdates')}</button>
          {updates && (
            <span className="muted">
              {updates.available
                ? `${updates.manager}: ${updates.count} ${t('settings.updatesAvailable')}`
                : updates.message || t('settings.updatesUnsupported')}
            </span>
          )}
        </div>
        {updates && updates.packages.length > 0 && (
          <pre className="log-view" style={{ marginTop: 8 }}>{updates.packages.join('\n')}</pre>
        )}
      </Card>
      <Card title={t('settings.backupTitle')}>
        <p className="muted">{t('settings.backupDesc')}</p>
        <div className="inline-form">
          <button className="btn btn-primary" onClick={() => void downloadBackup()} disabled={backupBusy || !opsInfo?.backup.sqlite_supported}>
            {backupBusy ? t('settings.downloading') : t('settings.downloadBackup')}
          </button>
          {upgradeInfo && <span className="muted">{t('settings.currentVersion')}: {upgradeInfo.current_version}</span>}
        </div>
        {upgradeInfo && (
          <>
            <h3>{t('settings.upgradeTitle')}</h3>
            <ol className="upgrade-steps">
              {upgradeInfo.upgrade_steps.map((s) => <li key={s}>{s}</li>)}
            </ol>
            <a href={upgradeInfo.release_url} target="_blank" rel="noreferrer">{t('settings.releasePage')}</a>
          </>
        )}
      </Card>
    </>
  );
}

interface SessionItem {
  id: string;
  ip?: string | null;
  user_agent?: string | null;
  created_at: number;
  last_seen_at: number;
  expires_at: number;
  current: boolean;
}

interface TokenItem {
  id: string;
  name: string;
  scopes: string[];
  host_scope: string;
  created_at: number;
  last_used_at?: number | null;
  expires_at?: number | null;
  revoked_at?: number | null;
}

export function ProfilePage() {
  const { t, me, refreshMe } = useApp();
  const [error, setError] = useState<unknown>(null);
  const [message, setMessage] = useState('');
  const [displayName, setDisplayName] = useState(me?.user.display_name || '');
  const [email, setEmail] = useState(me?.user.email || '');
  const [currentPassword, setCurrentPassword] = useState('');
  const [newPassword, setNewPassword] = useState('');
  const [sessions, setSessions] = useState<SessionItem[]>([]);
  const [tokens, setTokens] = useState<TokenItem[]>([]);
  const [tokenName, setTokenName] = useState('');
  const [tokenScopes, setTokenScopes] = useState('');
  const [newSecret, setNewSecret] = useState('');
  const [totpPassword, setTotpPassword] = useState('');
  const [totpSetup, setTotpSetup] = useState<{ secret: string; otpauth_url: string } | null>(null);
  const [totpCode, setTotpCode] = useState('');
  const [totpRecoveryCodes, setTotpRecoveryCodes] = useState<string[]>([]);
  const [totpDisablePassword, setTotpDisablePassword] = useState('');
  const [totpDisableCode, setTotpDisableCode] = useState('');

  const loadExtra = useCallback(async () => {
    try {
      const [s, tok] = await Promise.all([
        api<{ items: SessionItem[] }>('/auth/sessions').catch(() => ({ items: [] })),
        api<{ items: TokenItem[] }>('/tokens').catch(() => ({ items: [] })),
      ]);
      setSessions(s.items);
      setTokens(tok.items);
    } catch (err) { setError(err); }
  }, []);

  useEffect(() => {
    if (me) {
      setDisplayName(me.user.display_name);
      setEmail(me.user.email || '');
    }
    void loadExtra();
  }, [me, loadExtra]);

  if (!me) return null;

  async function saveProfile(e: FormEvent) {
    e.preventDefault();
    setError(null); setMessage('');
    try {
      await api('/auth/profile', {
        method: 'PATCH',
        body: JSON.stringify({ display_name: displayName, email: email || null }),
      });
      await refreshMe();
      setMessage(t('common.success'));
    } catch (err) { setError(err); }
  }

  async function changePassword(e: FormEvent) {
    e.preventDefault();
    setError(null); setMessage('');
    try {
      await api('/auth/password', {
        method: 'POST',
        body: JSON.stringify({ current_password: currentPassword, new_password: newPassword }),
      });
      setCurrentPassword('');
      setNewPassword('');
      setMessage(t('profile.passwordChanged'));
      void loadExtra();
    } catch (err) { setError(err); }
  }

  async function revokeSession(id: string) {
    setError(null);
    try {
      await api(`/auth/sessions/${id}`, { method: 'DELETE' });
      void loadExtra();
    } catch (err) { setError(err); }
  }

  async function logoutAll() {
    if (!(await confirmDialog({ message: t('profile.logoutAllConfirm'), danger: true }))) return;
    setError(null);
    try {
      await api('/auth/logout-all', { method: 'POST' });
      window.location.href = '/login';
    } catch (err) { setError(err); }
  }

  async function createToken(e: FormEvent) {
    e.preventDefault();
    setError(null); setMessage(''); setNewSecret('');
    try {
      const scopes = tokenScopes.split(',').map((s) => s.trim()).filter(Boolean);
      const res = await api<{ token: TokenItem; secret: string }>('/tokens', {
        method: 'POST',
        body: JSON.stringify({ name: tokenName, scopes: scopes.length ? scopes : null }),
      });
      setTokenName('');
      setTokenScopes('');
      setNewSecret(res.secret);
      void loadExtra();
    } catch (err) { setError(err); }
  }

  async function revokeToken(id: string) {
    if (!(await confirmDialog({ message: t('profile.revokeTokenConfirm'), danger: true }))) return;
    setError(null);
    try {
      await api(`/tokens/${id}`, { method: 'DELETE' });
      void loadExtra();
    } catch (err) { setError(err); }
  }

  async function startTotpSetup(e: FormEvent) {
    e.preventDefault();
    setError(null); setMessage('');
    try {
      const res = await api<{ secret: string; otpauth_url: string }>('/auth/totp/setup', {
        method: 'POST',
        body: JSON.stringify({ password: totpPassword }),
      });
      setTotpSetup(res);
      setTotpPassword('');
    } catch (err) { setError(err); }
  }

  async function enableTotp(e: FormEvent) {
    e.preventDefault();
    setError(null); setMessage('');
    try {
      const res = await api<{ enabled: boolean; recovery_codes: string[] }>('/auth/totp/enable', {
        method: 'POST',
        body: JSON.stringify({ code: totpCode }),
      });
      setTotpRecoveryCodes(res.recovery_codes);
      setTotpCode('');
      setTotpSetup(null);
      await refreshMe();
      setMessage(t('profile.totpEnabled'));
    } catch (err) { setError(err); }
  }

  async function disableTotp(e: FormEvent) {
    e.preventDefault();
    setError(null); setMessage('');
    try {
      await api('/auth/totp/disable', {
        method: 'POST',
        body: JSON.stringify({ password: totpDisablePassword, code: totpDisableCode }),
      });
      setTotpDisablePassword('');
      setTotpDisableCode('');
      setTotpRecoveryCodes([]);
      await refreshMe();
      setMessage(t('profile.totpDisabled'));
    } catch (err) { setError(err); }
  }

  return (
    <>
      <PageHeader title={t('profile.title')} />
      <ErrorBox error={error} />
      {message && <div className="alert alert-ok">{message}</div>}
      <Card title={me.user.username}>
        <div className="kv">
          <span>{t('common.status')}</span><strong>{me.user.status}</strong>
          <span>TOTP</span><strong>{me.user.totp_enabled ? 'enabled' : 'disabled'}</strong>
          <span>{t('profile.roles')}</span><strong>{me.roles.map((r) => r.role_name).join(', ')}</strong>
        </div>
        <h3>{t('profile.permissions')}</h3>
        <div className="tag-list">{me.permissions.map((p) => <span className="badge" key={p}>{p}</span>)}</div>
      </Card>
      <Card title={t('profile.editProfile')}>
        <form className="form-grid" onSubmit={saveProfile}>
          <label>{t('profile.displayName')}<input value={displayName} onChange={(e) => setDisplayName(e.target.value)} required /></label>
          <label>Email<input value={email} onChange={(e) => setEmail(e.target.value)} /></label>
          <div><button className="btn btn-primary">{t('common.save')}</button></div>
        </form>
      </Card>
      <Card title={t('profile.changePassword')}>
        <form className="form-grid" onSubmit={changePassword}>
          <label>{t('profile.currentPassword')}<input type="password" value={currentPassword} onChange={(e) => setCurrentPassword(e.target.value)} required /></label>
          <label>{t('profile.newPassword')}<input type="password" value={newPassword} onChange={(e) => setNewPassword(e.target.value)} required minLength={10} /></label>
          <div><button className="btn btn-primary">{t('profile.changePassword')}</button></div>
        </form>
      </Card>
      <Card title={t('profile.totp')}>
        {totpRecoveryCodes.length > 0 && (
          <div className="alert alert-warn">
            <strong>{t('profile.recoveryCodesOnce')}</strong>
            <div className="tag-list">{totpRecoveryCodes.map((c) => <span className="badge mono" key={c}>{c}</span>)}</div>
          </div>
        )}
        {me.user.totp_enabled ? (
          <form className="form-grid" onSubmit={disableTotp}>
            <label>{t('auth.password')}<input type="password" value={totpDisablePassword} onChange={(e) => setTotpDisablePassword(e.target.value)} required /></label>
            <label>{t('profile.totpCode')}<input value={totpDisableCode} onChange={(e) => setTotpDisableCode(e.target.value)} required /></label>
            <div><button className="btn btn-danger">{t('profile.disableTotp')}</button></div>
          </form>
        ) : totpSetup ? (
          <>
            <div className="kv">
              <span>{t('profile.totpSecret')}</span><strong className="mono">{totpSetup.secret}</strong>
              <span>{t('profile.otpauthUrl')}</span><strong className="mono small">{totpSetup.otpauth_url}</strong>
            </div>
            <form className="inline-form" onSubmit={enableTotp}>
              <input placeholder={t('profile.totpCode')} value={totpCode} onChange={(e) => setTotpCode(e.target.value)} required />
              <button className="btn btn-primary">{t('profile.enableTotp')}</button>
            </form>
          </>
        ) : (
          <form className="inline-form" onSubmit={startTotpSetup}>
            <input type="password" placeholder={t('auth.password')} value={totpPassword} onChange={(e) => setTotpPassword(e.target.value)} required />
            <button className="btn btn-primary">{t('profile.setupTotp')}</button>
          </form>
        )}
      </Card>
      <Card title={t('profile.sessions')} actions={<button className="btn btn-sm btn-danger" onClick={() => void logoutAll()}>{t('profile.logoutAll')}</button>}>
        <Table head={['IP', 'User-Agent', t('common.time'), '']}>
          {sessions.map((s) => (
            <tr key={s.id}>
              <td>{s.ip || '-'}</td>
              <td className="mono small">{s.user_agent || '-'}</td>
              <td>{formatTs(s.last_seen_at)}</td>
              <td>
                {s.current ? <span className="badge">{t('profile.currentSession')}</span> :
                  <button className="btn btn-sm btn-danger" onClick={() => void revokeSession(s.id)}>{t('profile.revoke')}</button>}
              </td>
            </tr>
          ))}
        </Table>
      </Card>
      <Card title={t('profile.tokens')}>
        <form className="inline-form" onSubmit={createToken}>
          <input placeholder={t('profile.tokenName')} value={tokenName} onChange={(e) => setTokenName(e.target.value)} required />
          <input placeholder={t('profile.tokenScopesPlaceholder')} value={tokenScopes} onChange={(e) => setTokenScopes(e.target.value)} />
          <button className="btn btn-primary">{t('profile.createToken')}</button>
        </form>
        {newSecret && <div className="alert alert-warn mono">{t('profile.tokenOnce')}: {newSecret}</div>}
        <Table head={[t('common.name'), 'Scopes', 'Last used', t('common.time'), '']}>
          {tokens.map((tok) => (
            <tr key={tok.id}>
              <td>{tok.name}</td>
              <td className="mono small">{tok.scopes.join(', ')}</td>
              <td>{formatTs(tok.last_used_at)}</td>
              <td>{formatTs(tok.created_at)}</td>
              <td>
                {tok.revoked_at ? <span className="badge">{t('profile.revoked')}</span> :
                  <button className="btn btn-sm btn-danger" onClick={() => void revokeToken(tok.id)}>{t('profile.revoke')}</button>}
              </td>
            </tr>
          ))}
        </Table>
      </Card>
    </>
  );
}
