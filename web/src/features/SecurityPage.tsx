import { useCallback, useEffect, useState } from 'react';
import { api } from '../api/client';
import { useApp } from '../app/context';
import { Card, Empty, ErrorBox, PageHeader, Table } from '../components/ui';

export function SecurityPage() {
  const { t } = useApp();
  const [data, setData] = useState<Record<string, unknown> | null>(null);
  const [error, setError] = useState<unknown>(null);

  const load = useCallback(async () => {
    try { setData(await api('/hosts/local/security')); setError(null); } catch (err) { setError(err); }
  }, []);
  useEffect(() => { void load(); }, [load]);

  const baseline = (data?.baseline as Array<{ id: string; title: string; status: string; detail?: string }> | undefined) || [];
  const firewall = data?.firewall as { backend?: string; active?: boolean; rules?: number } | undefined;
  const ssh = data?.ssh as { enabled?: boolean; port?: number; password_auth?: boolean; permit_root_login?: string } | undefined;
  const fail2ban = data?.fail2ban as { installed?: boolean; active?: boolean; jails?: number } | undefined;

  return (
    <>
      <PageHeader title={t('security.title')} actions={<button className="btn" onClick={() => void load()}>{t('common.refresh')}</button>} />
      <ErrorBox error={error} />
      <div className="stat-grid">
        <div className="stat"><div className="stat-label">{t('security.firewall')}</div><div className="stat-value small">{firewall ? (firewall.active ? `${firewall.backend || 'active'}` : 'inactive') : '-'}</div><div className="muted">{firewall?.rules ?? 0} rules</div></div>
        <div className="stat"><div className="stat-label">{t('security.ssh')}</div><div className="stat-value small">{ssh?.enabled === false ? 'disabled' : `port ${ssh?.port ?? '-'}`}</div><div className="muted">password auth: {ssh?.password_auth ? 'yes' : 'no'} · root: {ssh?.permit_root_login || '-'}</div></div>
        <div className="stat"><div className="stat-label">{t('security.fail2ban')}</div><div className="stat-value small">{fail2ban?.active ? 'active' : (fail2ban?.installed ? 'installed' : 'not installed')}</div><div className="muted">{fail2ban?.jails ?? 0} jails</div></div>
      </div>
      <Card title={t('security.baseline')}>
        {baseline.length === 0 ? <Empty /> : (
          <Table head={['Check', 'Status', 'Detail']}>
            {baseline.map((c) => <tr key={c.id}><td>{c.title}</td><td>{c.status}</td><td>{c.detail || '-'}</td></tr>)}
          </Table>
        )}
      </Card>
      {data && <Card title={t('common.detail')}><pre className="log-view">{JSON.stringify(data, null, 2)}</pre></Card>}
    </>
  );
}
