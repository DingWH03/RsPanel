import type { ReactNode } from 'react';
import { useApp } from '../app/context';

export function PageHeader({ title, actions }: { title: string; actions?: ReactNode }) {
  return (
    <div className="page-header">
      <h1>{title}</h1>
      {actions && <div className="actions">{actions}</div>}
    </div>
  );
}

export function Card({ title, children, actions }: { title?: string; children: ReactNode; actions?: ReactNode }) {
  return (
    <section className="card">
      {(title || actions) && (
        <div className="card-head">
          {title && <h2>{title}</h2>}
          {actions}
        </div>
      )}
      <div className="card-body">{children}</div>
    </section>
  );
}

export function ErrorBox({ error }: { error: unknown }) {
  if (!error) return null;
  const anyErr = error as { message?: string; problem?: { code?: string; request_id?: string; detail?: string } };
  const p = anyErr.problem;
  return (
    <div className="alert alert-error" role="alert">
      <strong>{p?.code || 'error'}</strong>: {p?.detail || anyErr.message || String(error)}
      {p?.request_id && <span className="muted"> (request_id: {p.request_id})</span>}
    </div>
  );
}

export function Empty({ text }: { text?: string }) {
  const { t } = useApp();
  return <div className="empty">{text || t('common.empty')}</div>;
}

export function Table({ head, children }: { head: string[]; children: ReactNode }) {
  return (
    <div className="table-wrap">
      <table>
        <thead>
          <tr>{head.map((h) => <th key={h}>{h}</th>)}</tr>
        </thead>
        <tbody>{children}</tbody>
      </table>
    </div>
  );
}

export function Loading() {
  const { t } = useApp();
  return <div className="muted">{t('common.loading')}</div>;
}

export function Badge({ tone = 'default', children }: { tone?: 'default' | 'ok' | 'warn' | 'danger'; children: ReactNode }) {
  return <span className={`badge badge-${tone}`}>{children}</span>;
}
