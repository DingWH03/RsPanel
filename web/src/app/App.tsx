import { lazy, Suspense } from 'react';
import { Navigate, Route, Routes } from 'react-router-dom';
import { Layout } from '../components/Layout';
import { Loading } from '../components/ui';
import { ConfirmHost } from '../components/confirm';
import { useApp } from './context';
import { LoginPage, SetupPage } from '../features/AuthPages';

const DashboardPage = lazy(() => import('../features/DashboardPage').then((m) => ({ default: m.DashboardPage })));
const TerminalPage = lazy(() => import('../features/TerminalPage').then((m) => ({ default: m.TerminalPage })));
const FilesPage = lazy(() => import('../features/FilesPage').then((m) => ({ default: m.FilesPage })));
const ServicesPage = lazy(() => import('../features/ServicesPage').then((m) => ({ default: m.ServicesPage })));
const SitesPage = lazy(() => import('../features/SitesPages').then((m) => ({ default: m.SitesPage })));
const CertificatesPage = lazy(() => import('../features/SitesPages').then((m) => ({ default: m.CertificatesPage })));
const DatabasesPage = lazy(() => import('../features/ServicePages').then((m) => ({ default: m.DatabasesPage })));
const ContainersPage = lazy(() => import('../features/ServicePages').then((m) => ({ default: m.ContainersPage })));
const AppsPage = lazy(() => import('../features/ServicePages').then((m) => ({ default: m.AppsPage })));
const SecurityPage = lazy(() => import('../features/SecurityPage').then((m) => ({ default: m.SecurityPage })));
const JobsPage = lazy(() => import('../features/OpsPages').then((m) => ({ default: m.JobsPage })));
const AuditPage = lazy(() => import('../features/OpsPages').then((m) => ({ default: m.AuditPage })));
const AlertsPage = lazy(() => import('../features/OpsPages').then((m) => ({ default: m.AlertsPage })));
const PluginsPage = lazy(() => import('../features/OpsPages').then((m) => ({ default: m.PluginsPage })));
const UsersPage = lazy(() => import('../features/AdminPages').then((m) => ({ default: m.UsersPage })));
const SettingsPage = lazy(() => import('../features/AdminPages').then((m) => ({ default: m.SettingsPage })));
const ProfilePage = lazy(() => import('../features/AdminPages').then((m) => ({ default: m.ProfilePage })));
const LogsPage = lazy(() => import('../features/LogsPage').then((m) => ({ default: m.LogsPage })));

function Protected({ children }: { children: React.ReactNode }) {
  const { me, authLoading } = useApp();
  if (authLoading) return <div className="auth-page">Loading…</div>;
  if (!me) return <Navigate to="/login" replace />;
  return <>{children}</>;
}

function PageFallback() {
  return <div className="page-loader"><Loading /></div>;
}

export function App() {
  return (
    <>
    <Suspense fallback={<PageFallback />}>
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
    </Suspense>
    <ConfirmHost />
    </>
  );
}
