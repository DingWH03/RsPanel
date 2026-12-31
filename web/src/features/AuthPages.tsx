import { useEffect, useState, type FormEvent } from 'react';
import { Link, useNavigate } from 'react-router-dom';
import { api, ApiError } from '../api/client';
import { useApp, type AuthMe } from '../app/context';
import { ErrorBox } from '../components/ui';

interface LoginResp {
  user: { id: string; username: string; display_name: string; email?: string | null; status: string; totp_enabled: boolean; created_at: number; roles: string[] };
  permissions: string[];
  csrf_token: string;
}

function toMe(resp: LoginResp): AuthMe {
  return {
    user: { ...resp.user, last_login_at: null },
    permissions: resp.permissions,
    host_scope: 'all',
    roles: resp.user.roles.map((r) => ({ role_id: r, role_name: r, scope_type: 'global', scope_id: '' })),
    initialized: true,
  };
}

export function LoginPage() {
  const { t, setSession } = useApp();
  const navigate = useNavigate();
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    api<{ initialized: boolean }>('/auth/status')
      .then((s) => { if (!s.initialized) navigate('/setup', { replace: true }); })
      .catch(() => undefined);
  }, [navigate]);

  async function submit(e: FormEvent) {
    e.preventDefault();
    setError(null);
    setBusy(true);
    try {
      const resp = await api<LoginResp>('/auth/login', { method: 'POST', body: JSON.stringify({ username, password }) });
      setSession(resp.csrf_token, toMe(resp));
      navigate('/dashboard', { replace: true });
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="auth-page">
      <form className="auth-card" onSubmit={submit}>
        <h1>{t('auth.loginTitle')}</h1>
        <ErrorBox error={error} />
        <label>
          {t('auth.username')}
          <input autoComplete="username" value={username} onChange={(e) => setUsername(e.target.value)} required />
        </label>
        <label>
          {t('auth.password')}
          <input type="password" autoComplete="current-password" value={password} onChange={(e) => setPassword(e.target.value)} required />
        </label>
        <button className="btn btn-primary" disabled={busy}>{t('auth.login')}</button>
        <div className="muted">
          <Link to="/setup">{t('auth.setup')}</Link>
        </div>
      </form>
    </div>
  );
}

export function SetupPage() {
  const { t, setSession } = useApp();
  const navigate = useNavigate();
  const [token, setToken] = useState('');
  const [username, setUsername] = useState('admin');
  const [password, setPassword] = useState('');
  const [confirm, setConfirm] = useState('');
  const [error, setError] = useState<unknown>(null);
  const [status, setStatus] = useState<{ initialized: boolean; setup_token_available: boolean } | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    api<{ initialized: boolean; setup_token_available: boolean }>('/auth/status').then(setStatus).catch(() => undefined);
  }, []);

  async function submit(e: FormEvent) {
    e.preventDefault();
    setError(null);
    if (password !== confirm) {
      setError(new ApiError({ code: 'password_mismatch', detail: 'passwords do not match' }, 400));
      return;
    }
    setBusy(true);
    try {
      const resp = await api<LoginResp>('/auth/setup', { method: 'POST', body: JSON.stringify({ token, username, password }) });
      setSession(resp.csrf_token, toMe(resp));
      navigate('/dashboard', { replace: true });
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="auth-page">
      <form className="auth-card" onSubmit={submit}>
        <h1>{t('auth.setupTitle')}</h1>
        {status?.initialized && (
          <div className="alert alert-info">RsPanel is already initialized. <Link to="/login">{t('auth.login')}</Link></div>
        )}
        {status && !status.initialized && !status.setup_token_available && (
          <div className="alert alert-warn">Run <code>sudo rspanel-ctl setup-token</code> first to generate a setup token.</div>
        )}
        <ErrorBox error={error} />
        <label>
          {t('auth.setupToken')}
          <input value={token} onChange={(e) => setToken(e.target.value)} required />
        </label>
        <label>
          {t('auth.username')}
          <input autoComplete="username" value={username} onChange={(e) => setUsername(e.target.value)} required minLength={2} maxLength={64} />
        </label>
        <label>
          {t('auth.password')}
          <input type="password" autoComplete="new-password" value={password} onChange={(e) => setPassword(e.target.value)} required minLength={10} />
        </label>
        <label>
          {t('common.confirm')} {t('auth.password')}
          <input type="password" autoComplete="new-password" value={confirm} onChange={(e) => setConfirm(e.target.value)} required minLength={10} />
        </label>
        <button className="btn btn-primary" disabled={busy || status?.initialized}>{t('auth.setup')}</button>
      </form>
    </div>
  );
}
