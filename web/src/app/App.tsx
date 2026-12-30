import { Navigate, Route, Routes } from 'react-router-dom';
import { Layout } from '../components/Layout';
import { useApp } from './context';
import { LoginPage, SetupPage } from '../features/AuthPages';
import { DashboardPage } from '../features/DashboardPage';
import { TerminalPage } from '../features/TerminalPage';
import { FilesPage } from '../features/FilesPage';
import { ServicesPage } from '../features/ServicesPage';
import { SitesPage, CertificatesPage } from '../features/SitesPages';
import { DatabasesPage, ContainersPage, AppsPage } from '../features/ServicePages';
import { SecurityPage } from '../features/SecurityPage';
import { JobsPage, AuditPage, AlertsPage, PluginsPage } from '../features/OpsPages';
import { UsersPage, SettingsPage, ProfilePage } from '../features/AdminPages';
import { LogsPage } from '../features/LogsPage';

function Protected({ children }: { children: React.ReactNode }) {
  const { me, authLoading } = useApp();
  if (authLoading) return <div className="auth-page">Loading…</div>;
  if (!me) return <Navigate to="/login" replace />;
  return <>{children}</>;
}

export function App() {
  return (
    <Routes>
      <Route path="/login" element={<LoginPage />} />
      <Route path="/setup" element={<SetupPage />} />
      <Route
        element={
          <Protected>
            <Layout />
          </Protected>
        }
      >
        <Route path="/" element={<Navigate to="/dashboard" replace />} />
        <Route path="/dashboard" element={<DashboardPage />} />
        <Route path="/terminal" element={<TerminalPage />} />
        <Route path="/files" element={<FilesPage />} />
        <Route path="/services" element={<ServicesPage />} />
        <Route path="/sites" element={<SitesPage />} />
        <Route path="/certificates" element={<CertificatesPage />} />
        <Route path="/databases" element={<DatabasesPage />} />
        <Route path="/containers" element={<ContainersPage />} />
        <Route path="/apps" element={<AppsPage />} />
        <Route path="/security" element={<SecurityPage />} />
        <Route path="/jobs" element={<JobsPage />} />
        <Route path="/logs" element={<LogsPage />} />
        <Route path="/users" element={<UsersPage />} />
        <Route path="/audit" element={<AuditPage />} />
        <Route path="/alerts" element={<AlertsPage />} />
        <Route path="/plugins" element={<PluginsPage />} />
        <Route path="/settings" element={<SettingsPage />} />
        <Route path="/profile" element={<ProfilePage />} />
      </Route>
      <Route path="*" element={<Navigate to="/dashboard" replace />} />
    </Routes>
  );
}
