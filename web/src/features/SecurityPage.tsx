import { useCallback, useEffect, useState, type FormEvent } from 'react';
import { api, apiUrl } from '../api/client';
import { useApp } from '../app/context';
import { Card, Empty, ErrorBox, PageHeader, Table } from '../components/ui';
import { confirmDialog } from '../components/confirm';

interface FirewallRule { action: string; protocol: string; port?: string; source?: string; interface?: string; comment?: string }
interface FirewallStatus { backend?: string | null; available: boolean; active: boolean; default_inbound: string; rules: FirewallRule[]; version?: string; summary?: string }
interface SshPending { operation_id: string; expires_at: number; created_at?: number }
interface SshStatus {
  available: boolean; port: number; password_authentication: string; permit_root_login: string;
  pubkey_authentication?: string; max_auth_tries?: string; permit_empty_passwords?: string;
  allow_tcp_forwarding?: string; x11_forwarding?: string; managed_fragment?: string | null;
  managed_fragment_path?: string; pending?: SshPending[];
}
interface Fail2banJail { name: string; currently_banned: number; total_banned: number; banned_ips: string[] }
interface Fail2banStatus { installed?: boolean; available?: boolean; active: boolean; version?: string | null; jails?: Fail2banJail[]; managed_config?: string | null; managed_config_path?: string }
interface BaselineCheck { id: string; title: string; status: string; detail?: string; remediation?: string | null }
interface SshApplyResult { operation_id: string; confirm_token: string; expires_at: number; message?: string }

const EMPTY_RULE: FirewallRule = { action: 'allow', protocol: 'tcp', port: '', source: '', interface: '', comment: '' };

export function SecurityPage() {
  const { t } = useApp();
  const [firewall, setFirewall] = useState<FirewallStatus | null>(null);
  const [ssh, setSsh] = useState<SshStatus | null>(null);
  const [fail2ban, setFail2ban] = useState<Fail2banStatus | null>(null);
  const [baseline, setBaseline] = useState<BaselineCheck[]>([]);
  const [fwDefault, setFwDefault] = useState('deny');
  const [fwRules, setFwRules] = useState<FirewallRule[]>([]);
  const [newRule, setNewRule] = useState<FirewallRule>(EMPTY_RULE);
  const [sshForm, setSshForm] = useState({
    port: '', password_authentication: '', permit_root_login: '', pubkey_authentication: '',
    max_auth_tries: '', permit_empty_passwords: '', allow_tcp_forwarding: '', x11_forwarding: '',
  });
  const [sshConfirm, setSshConfirm] = useState<SshApplyResult | null>(null);
  const [tick, setTick] = useState(Date.now());
  const [jailForm, setJailForm] = useState({ jail: 'sshd', enabled: '', maxretry: '', bantime: '', findtime: '' });
  const [error, setError] = useState<unknown>(null);
  const [notice, setNotice] = useState('');

  const load = useCallback(async () => {
    try {
      const [fw, sh, f2b, base] = await Promise.all([
        api<FirewallStatus>('/hosts/local/security/firewall'),
        api<SshStatus>('/hosts/local/security/ssh'),
        api<Fail2banStatus>('/hosts/local/security/fail2ban'),
        api<{ checks: BaselineCheck[] }>('/hosts/local/security/baseline'),
      ]);
      setFirewall(fw);
      setFwDefault(fw.default_inbound || 'deny');
      setFwRules(fw.rules || []);
      setSsh(sh);
      setFail2ban(f2b);
      setBaseline(base.checks || []);
      setError(null);
    } catch (err) { setError(err); }
  }, []);
  useEffect(() => { void load(); }, [load]);
  useEffect(() => {
    const es = new EventSource(apiUrl('/events/stream?topics=resources'));
    es.onmessage = (ev) => {
      try {
        const data = JSON.parse(ev.data) as { type?: string };
        if (data.type && (data.type.startsWith('security.') || data.type.startsWith('ssh.'))) void load();
      } catch {
        // ignore malformed events
      }
    };
    return () => es.close();
  }, [load]);
  useEffect(() => {
    if (!sshConfirm) return;
    const timer = window.setInterval(() => setTick(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [sshConfirm]);

  async function applyFirewall() {
    if (!firewall) return;
    if (!(await confirmDialog({ message: t('security.firewallConfirm'), danger: true }))) return;
    setError(null); setNotice('');
    try {
      const cleaned = fwRules.map((r) => ({
        action: r.action,
        protocol: r.protocol || 'any',
        ...(r.port ? { port: r.port } : {}),
        ...(r.source ? { source: r.source } : {}),
        ...(r.interface ? { interface: r.interface } : {}),
        ...(r.comment ? { comment: r.comment } : {}),
      }));
      await api('/hosts/local/security/firewall/apply', {
        method: 'POST',
        body: JSON.stringify({ default_inbound: fwDefault, rules: cleaned, expected_version: firewall.version, confirm: true }),
      });
      setNotice(t('security.fwApplied'));
      void load();
    } catch (err) { setError(err); }
  }

  async function toggleFirewall(enabled: boolean) {
    if (!(await confirmDialog({ message: enabled ? t('security.enableConfirm') : t('security.disableConfirm'), danger: true }))) return;
    setError(null); setNotice('');
    try {
      await api(`/hosts/local/security/firewall/${enabled ? 'enable' : 'disable'}`, {
        method: 'POST', body: JSON.stringify({ confirm: true }),
      });
      setNotice(enabled ? t('security.fwEnabled') : t('security.fwDisabled'));
      void load();
    } catch (err) { setError(err); }
  }

  function addRule(e: FormEvent) {
    e.preventDefault();
    const rule: FirewallRule = {
      action: newRule.action,
      protocol: newRule.protocol,
      ...(newRule.port?.trim() ? { port: newRule.port.trim() } : {}),
      ...(newRule.source?.trim() ? { source: newRule.source.trim() } : {}),
      ...(newRule.interface?.trim() ? { interface: newRule.interface.trim() } : {}),
      ...(newRule.comment?.trim() ? { comment: newRule.comment.trim() } : {}),
    };
    setFwRules([...fwRules, rule]);
    setNewRule(EMPTY_RULE);
  }

  async function applySsh(e: FormEvent) {
    e.preventDefault();
    setError(null); setNotice('');
    const options: Record<string, unknown> = {};
    if (sshForm.port.trim()) options.port = Number(sshForm.port);
    if (sshForm.password_authentication) options.password_authentication = sshForm.password_authentication === 'yes';
    if (sshForm.permit_root_login) options.permit_root_login = sshForm.permit_root_login;
    if (sshForm.pubkey_authentication) options.pubkey_authentication = sshForm.pubkey_authentication === 'yes';
    if (sshForm.max_auth_tries.trim()) options.max_auth_tries = Number(sshForm.max_auth_tries);
    if (sshForm.permit_empty_passwords) options.permit_empty_passwords = sshForm.permit_empty_passwords === 'yes';
    if (sshForm.allow_tcp_forwarding) options.allow_tcp_forwarding = sshForm.allow_tcp_forwarding;
    if (sshForm.x11_forwarding) options.x11_forwarding = sshForm.x11_forwarding === 'yes';
    if (Object.keys(options).length === 0) {
      setNotice(t('security.sshNoOptions'));
      return;
    }
    if (!(await confirmDialog({ message: t('security.sshApplyConfirm'), danger: true }))) return;
    try {
      const res = await api<SshApplyResult>('/hosts/local/security/ssh/apply', {
        method: 'POST',
        body: JSON.stringify({ options, ttl_secs: 60 }),
      });
      setSshConfirm(res);
      setTick(Date.now());
      setNotice(res.message || t('security.sshApplied'));
      void load();
    } catch (err) { setError(err); }
  }

  async function confirmSsh() {
    if (!sshConfirm) return;
    setError(null);
    try {
      await api('/hosts/local/security/ssh/confirm', {
        method: 'POST',
        body: JSON.stringify({ confirm_token: sshConfirm.confirm_token }),
      });
      setSshConfirm(null);
      setNotice(t('security.sshConfirmed'));
      void load();
    } catch (err) { setError(err); }
  }

  async function installFail2ban() {
    setError(null); setNotice('');
    try {
      const job = await api<{ id: string }>('/hosts/local/security/fail2ban/install', { method: 'POST' });
      setNotice(`${t('security.f2bInstallQueued')}: ${job.id}`);
      window.setTimeout(() => void load(), 6000);
    } catch (err) { setError(err); }
  }

  async function setJail(e: FormEvent) {
    e.preventDefault();
    setError(null); setNotice('');
    const params: Record<string, number> = {};
    if (jailForm.maxretry.trim()) params.maxretry = Number(jailForm.maxretry);
    if (jailForm.bantime.trim()) params.bantime = Number(jailForm.bantime);
    if (jailForm.findtime.trim()) params.findtime = Number(jailForm.findtime);
    const body: Record<string, unknown> = {};
    if (jailForm.enabled) body.enabled = jailForm.enabled === 'true';
    if (Object.keys(params).length > 0) body.params = params;
    if (Object.keys(body).length === 0) { setNotice(t('security.f2bNoChanges')); return; }
    try {
      await api(`/hosts/local/security/fail2ban/jails/${encodeURIComponent(jailForm.jail)}`, {
        method: 'PATCH', body: JSON.stringify(body),
      });
      setNotice(t('security.f2bSaved'));
      void load();
    } catch (err) { setError(err); }
  }

  async function unban(jail: string, ip: string) {
    setError(null);
    try {
      await api(`/hosts/local/security/fail2ban/jails/${encodeURIComponent(jail)}/unban`, {
        method: 'POST', body: JSON.stringify({ ip }),
      });
      setNotice(`${t('security.f2bUnbanned')}: ${ip}`);
      void load();
    } catch (err) { setError(err); }
  }

  const remaining = sshConfirm ? Math.max(0, Math.ceil((sshConfirm.expires_at - tick) / 1000)) : 0;
  const selectBool = (value: string, onChange: (v: string) => void) => (
    <select value={value} onChange={(e) => onChange(e.target.value)}>
      <option value="">-</option>
      <option value="yes">yes</option>
      <option value="no">no</option>
    </select>
  );

  return (
    <>
      <PageHeader title={t('security.title')} actions={<button className="btn" onClick={() => void load()}>{t('common.refresh')}</button>} />
      <ErrorBox error={error} />
      {notice && <div className="alert alert-info">{notice}</div>}
      {sshConfirm && (
        <div className={`alert ${remaining > 0 ? 'alert-warn' : 'alert-danger'}`}>
          <strong>{t('security.sshPendingConfirm')}</strong>{' '}
          {remaining > 0
            ? `${t('security.sshRemaining')}: ${remaining}s`
            : t('security.sshWindowExpired')}
          {' '}
          {remaining > 0 && <button className="btn btn-sm btn-primary" onClick={() => void confirmSsh()}>{t('security.sshConfirmNow')}</button>}
        </div>
      )}

      <Card title={t('security.firewall')} actions={
        firewall?.available ? (
          <div className="inline-form">
            <span className="badge">{firewall.backend || '-'}</span>
            <span className="badge">{firewall.active ? t('common.active') : t('common.inactive')}</span>
            {firewall.active
              ? <button className="btn btn-sm btn-danger" onClick={() => void toggleFirewall(false)}>{t('security.disableFirewall')}</button>
              : <button className="btn btn-sm btn-primary" onClick={() => void toggleFirewall(true)}>{t('security.enableFirewall')}</button>}
          </div>
        ) : undefined
      }>
        {!firewall?.available ? <div className="muted">{t('security.fwNotSupported')}</div> : (
          <>
            <div className="inline-form">
              <label>{t('security.defaultInbound')}:</label>
              <select value={fwDefault} onChange={(e) => setFwDefault(e.target.value)}>
                <option value="deny">deny</option>
                <option value="allow">allow</option>
                <option value="reject">reject</option>
              </select>
              <button className="btn btn-primary" onClick={() => void applyFirewall()}>{t('security.applyFirewall')}</button>
              {firewall.version && <span className="muted mono">v{firewall.version}</span>}
            </div>
            <Table head={[t('security.action'), 'Proto', 'Port', 'Source', 'Interface', 'Comment', '']}>
              {fwRules.length === 0 && <tr><td colSpan={7}><Empty /></td></tr>}
              {fwRules.map((r, idx) => (
                <tr key={`${idx}-${r.action}-${r.port ?? ''}-${r.source ?? ''}`}>
                  <td>{r.action}</td><td>{r.protocol}</td><td className="mono">{r.port || 'any'}</td>
                  <td className="mono">{r.source || 'any'}</td><td>{r.interface || '-'}</td><td>{r.comment || '-'}</td>
                  <td><button className="btn btn-sm btn-danger" onClick={() => setFwRules(fwRules.filter((_, i) => i !== idx))}>{t('common.delete')}</button></td>
                </tr>
              ))}
            </Table>
            <form className="inline-form" onSubmit={addRule}>
              <select value={newRule.action} onChange={(e) => setNewRule({ ...newRule, action: e.target.value })}>
                <option value="allow">allow</option><option value="deny">deny</option><option value="reject">reject</option>
              </select>
              <select value={newRule.protocol} onChange={(e) => setNewRule({ ...newRule, protocol: e.target.value })}>
                <option value="tcp">tcp</option><option value="udp">udp</option><option value="any">any</option>
              </select>
              <input placeholder={t('security.port')} value={newRule.port || ''} onChange={(e) => setNewRule({ ...newRule, port: e.target.value })} />
              <input placeholder={t('security.source')} value={newRule.source || ''} onChange={(e) => setNewRule({ ...newRule, source: e.target.value })} />
              <input placeholder={t('security.interface')} value={newRule.interface || ''} onChange={(e) => setNewRule({ ...newRule, interface: e.target.value })} />
              <input placeholder={t('security.comment')} value={newRule.comment || ''} onChange={(e) => setNewRule({ ...newRule, comment: e.target.value })} />
              <button className="btn">{t('security.addRule')}</button>
            </form>
          </>
        )}
      </Card>

      <Card title={t('security.ssh')}>
        {!ssh ? <Empty /> : (
          <>
            <div className="stat-grid">
              <div className="stat"><div className="stat-label">{t('security.sshPort')}</div><div className="stat-value small">{ssh.port}</div></div>
              <div className="stat"><div className="stat-label">{t('security.sshPasswordAuth')}</div><div className="stat-value small">{ssh.password_authentication}</div></div>
              <div className="stat"><div className="stat-label">{t('security.sshRootLogin')}</div><div className="stat-value small">{ssh.permit_root_login}</div></div>
              <div className="stat"><div className="stat-label">MaxAuthTries</div><div className="stat-value small">{ssh.max_auth_tries ?? '-'}</div></div>
            </div>
            {ssh.pending && ssh.pending.length > 0 && (
              <div className="alert alert-warn">
                {t('security.sshPendingList')}: {ssh.pending.map((p) => `${p.operation_id.slice(0, 8)}… (${new Date(p.expires_at).toLocaleTimeString()})`).join(', ')}
              </div>
            )}
            <form className="inline-form" onSubmit={applySsh}>
              <input type="number" placeholder="Port" value={sshForm.port} onChange={(e) => setSshForm({ ...sshForm, port: e.target.value })} />
              <label>{t('security.passwordAuth')}</label>
              {selectBool(sshForm.password_authentication, (v) => setSshForm({ ...sshForm, password_authentication: v }))}
              <label>PermitRootLogin</label>
              <select value={sshForm.permit_root_login} onChange={(e) => setSshForm({ ...sshForm, permit_root_login: e.target.value })}>
                <option value="">-</option><option value="no">no</option><option value="prohibit-password">prohibit-password</option>
                <option value="yes">yes</option><option value="forced-commands-only">forced-commands-only</option>
              </select>
              <label>PubkeyAuthentication</label>
              {selectBool(sshForm.pubkey_authentication, (v) => setSshForm({ ...sshForm, pubkey_authentication: v }))}
              <input type="number" placeholder="MaxAuthTries" value={sshForm.max_auth_tries} onChange={(e) => setSshForm({ ...sshForm, max_auth_tries: e.target.value })} />
              <label>PermitEmptyPasswords</label>
              {selectBool(sshForm.permit_empty_passwords, (v) => setSshForm({ ...sshForm, permit_empty_passwords: v }))}
              <label>AllowTcpForwarding</label>
              <select value={sshForm.allow_tcp_forwarding} onChange={(e) => setSshForm({ ...sshForm, allow_tcp_forwarding: e.target.value })}>
                <option value="">-</option><option value="yes">yes</option><option value="no">no</option><option value="local">local</option><option value="remote">remote</option>
              </select>
              <label>X11Forwarding</label>
              {selectBool(sshForm.x11_forwarding, (v) => setSshForm({ ...sshForm, x11_forwarding: v }))}
              <button className="btn btn-primary">{t('security.sshApply')}</button>
            </form>
            {ssh.managed_fragment && (
              <details>
                <summary>{ssh.managed_fragment_path}</summary>
                <pre className="log-view">{ssh.managed_fragment}</pre>
              </details>
            )}
          </>
        )}
      </Card>

      <Card title={t('security.fail2ban')} actions={
        fail2ban && !fail2ban.installed ? (
          <button className="btn btn-primary btn-sm" onClick={() => void installFail2ban()}>{t('security.installFail2ban')}</button>
        ) : undefined
      }>
        {!fail2ban ? <Empty /> : (
          <>
            <div className="inline-form">
              <span className="badge">{fail2ban.installed ? (fail2ban.active ? t('common.active') : t('common.inactive')) : t('common.notInstalled')}</span>
              {fail2ban.version && <span className="muted">{fail2ban.version}</span>}
            </div>
            {fail2ban.installed && (
              <>
                <Table head={['Jail', t('security.currentlyBanned'), t('security.totalBanned'), t('security.bannedIps')]}>
                  {(fail2ban.jails || []).length === 0 && <tr><td colSpan={4}><Empty /></td></tr>}
                  {(fail2ban.jails || []).map((j) => (
                    <tr key={j.name}>
                      <td className="mono">{j.name}</td><td>{j.currently_banned}</td><td>{j.total_banned}</td>
                      <td>
                        {j.banned_ips.length === 0 ? '-' : j.banned_ips.map((ip) => (
                          <button key={ip} className="btn btn-sm" onClick={() => void unban(j.name, ip)} title={t('security.unban')}>
                            {ip} ×
                          </button>
                        ))}
                      </td>
                    </tr>
                  ))}
                </Table>
                <form className="inline-form" onSubmit={setJail}>
                  <input placeholder="jail" value={jailForm.jail} onChange={(e) => setJailForm({ ...jailForm, jail: e.target.value })} required />
                  <select value={jailForm.enabled} onChange={(e) => setJailForm({ ...jailForm, enabled: e.target.value })}>
                    <option value="">enabled -</option><option value="true">enabled</option><option value="false">disabled</option>
                  </select>
                  <input type="number" min="1" placeholder="maxretry" value={jailForm.maxretry} onChange={(e) => setJailForm({ ...jailForm, maxretry: e.target.value })} />
                  <input type="number" min="1" placeholder="bantime" value={jailForm.bantime} onChange={(e) => setJailForm({ ...jailForm, bantime: e.target.value })} />
                  <input type="number" min="1" placeholder="findtime" value={jailForm.findtime} onChange={(e) => setJailForm({ ...jailForm, findtime: e.target.value })} />
                  <button className="btn">{t('security.saveJail')}</button>
                </form>
                {fail2ban.managed_config && (
                  <details>
                    <summary>{fail2ban.managed_config_path}</summary>
                    <pre className="log-view">{fail2ban.managed_config}</pre>
                  </details>
                )}
              </>
            )}
          </>
        )}
      </Card>

      <Card title={t('security.baseline')}>
        {baseline.length === 0 ? <Empty /> : (
          <Table head={['Check', 'Status', 'Detail', t('security.remediation')]}>
            {baseline.map((c) => (
              <tr key={c.id}>
                <td>{c.title}</td>
                <td><span className={`badge badge-${c.status}`}>{c.status}</span></td>
                <td>{c.detail || '-'}</td>
                <td className="muted">{c.remediation || '-'}</td>
              </tr>
            ))}
          </Table>
        )}
      </Card>
    </>
  );
}
