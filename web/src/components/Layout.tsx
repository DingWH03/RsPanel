import { useState } from 'react';
import { NavLink, Outlet, useNavigate } from 'react-router-dom';
import { useApp } from '../app/context';
import { hasPermission } from '../lib/format';

const navItems: Array<{ to: string; label: string; perm?: string; group: string }> = [
  { to: '/dashboard', label: 'nav.dashboard', perm: 'host:read', group: 'host' },
  { to: '/terminal', label: 'nav.terminal', perm: 'terminal:use', group: 'host' },
  { to: '/files', label: 'nav.files', perm: 'files:read', group: 'host' },
  { to: '/services', label: 'nav.services', perm: 'host:read', group: 'host' },
  { to: '/sites', label: 'nav.sites', perm: 'sites:read', group: 'services' },
  { to: '/certificates', label: 'nav.certificates', perm: 'sites:read', group: 'services' },
  { to: '/databases', label: 'nav.databases', perm: 'databases:read', group: 'services' },
  { to: '/containers', label: 'nav.containers', perm: 'containers:read', group: 'services' },
  { to: '/apps', label: 'nav.apps', perm: 'apps:read', group: 'services' },
  { to: '/security', label: 'nav.security', perm: 'security:read', group: 'services' },
  { to: '/jobs', label: 'nav.jobs', group: 'ops' },
  { to: '/logs', label: 'nav.logs', perm: 'logs:read', group: 'ops' },
  { to: '/users', label: 'nav.users', perm: 'users:read', group: 'admin' },
  { to: '/audit', label: 'nav.audit', perm: 'audit:read', group: 'admin' },
  { to: '/alerts', label: 'nav.alerts', perm: 'alerts:read', group: 'admin' },
  { to: '/plugins', label: 'nav.plugins', perm: 'plugins:read', group: 'admin' },
  { to: '/settings', label: 'nav.settings', perm: 'settings:read', group: 'admin' },
];

const groupLabels: Record<string, string> = {
  host: 'Host',
  services: 'Services',
  ops: 'Operations',
  admin: 'Administration',
};

export function Layout() {
  const { t, me, lang, setLang, theme, toggleTheme, logout } = useApp();
  const navigate = useNavigate();
  const [sidebarOpen, setSidebarOpen] = useState(false);
  const items = navItems.filter((i) => !i.perm || hasPermission(me?.permissions ?? [], i.perm));
  const groups = [...new Set(items.map((i) => i.group))];

  return (
    <div className="shell">
      <aside className={`sidebar${sidebarOpen ? ' open' : ''}`}>
        <div className="brand">
          <span className="brand-mark">R</span>
          <span>{t('app.name')}</span>
          <small>v0.1.0</small>
        </div>
        <nav>
          {groups.map((g) => (
            <div className="nav-group" key={g}>
              <div className="nav-group-title">{groupLabels[g] ?? g}</div>
              {items.filter((i) => i.group === g).map((i) => (
                <NavLink key={i.to} to={i.to} onClick={() => setSidebarOpen(false)} className={({ isActive }) => (isActive ? 'nav-link active' : 'nav-link')}>
                  {t(i.label)}
                </NavLink>
              ))}
            </div>
          ))}
        </nav>
      </aside>
      {sidebarOpen && <button type="button" className="sidebar-backdrop" aria-label={t('nav.closeMenu')} onClick={() => setSidebarOpen(false)} />}
      <div className="main">
        <header className="topbar">
          <div className="topbar-left">
            <button
              type="button"
              className="btn btn-sm btn-ghost menu-toggle"
              aria-label={t('nav.menu')}
              aria-expanded={sidebarOpen}
              onClick={() => setSidebarOpen((v) => !v)}
            >
              ☰
            </button>
            <span className="host-pill">{t('common.host')}: local</span>
          </div>
          <div className="topbar-right">
            <select aria-label={t('common.language')} value={lang} onChange={(e) => setLang(e.target.value as 'zh-CN' | 'en')}>
              <option value="zh-CN">中文</option>
              <option value="en">English</option>
            </select>
            <button className="btn btn-ghost" onClick={toggleTheme} aria-label={t('common.theme')}>
              {theme === 'dark' ? '☀' : '☾'}
            </button>
            <NavLink to="/profile" className="user-link">{me?.user.display_name || me?.user.username}</NavLink>
            <button
              className="btn btn-ghost"
              onClick={async () => {
                await logout();
                navigate('/login');
              }}
            >
              {t('auth.logout')}
            </button>
          </div>
        </header>
        <main className="content">
          <Outlet />
        </main>
      </div>
    </div>
  );
}
