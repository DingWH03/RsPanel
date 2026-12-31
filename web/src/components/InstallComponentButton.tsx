import { useEffect, useRef, useState } from 'react';
import { api } from '../api/client';
import { useApp } from '../app/context';
import { ErrorBox } from './ui';
import { confirmDialog } from '../components/confirm';

interface Job {
  id: string;
  status: string;
  progress?: number | null;
  message?: string | null;
  error?: unknown;
}

export function InstallComponentButton({
  component,
  label,
  onInstalled,
}: {
  component: 'docker' | 'nginx';
  label: string;
  onInstalled: () => void;
}) {
  const { t } = useApp();
  const [jobId, setJobId] = useState<string | null>(null);
  const [job, setJob] = useState<Job | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const onDoneRef = useRef(onInstalled);

  useEffect(() => {
    onDoneRef.current = onInstalled;
  }, [onInstalled]);

  useEffect(() => {
    if (!jobId) return;
    let stopped = false;
    const poll = async () => {
      try {
        const latest = await api<Job>(`/jobs/${jobId}`);
        if (stopped) return;
        setJob(latest);
        if (latest.status === 'succeeded') {
          setBusy(false);
          setJobId(null);
          onDoneRef.current();
        } else if (latest.status === 'failed') {
          setBusy(false);
          setJobId(null);
          setError(new Error(latest.message || 'component installation failed'));
        }
      } catch (err) {
        if (!stopped) {
          setBusy(false);
          setJobId(null);
          setError(err);
        }
      }
    };
    void poll();
    const timer = window.setInterval(() => void poll(), 1500);
    return () => {
      stopped = true;
      window.clearInterval(timer);
    };
  }, [jobId]);

  async function start() {
    if (!(await confirmDialog({ message: `${label}?`, danger: true }))) return;
    setError(null);
    setBusy(true);
    try {
      const created = await api<Job>('/hosts/local/components/install', {
        method: 'POST',
        body: JSON.stringify({ component }),
      });
      setJob(created);
      setJobId(created.id);
    } catch (err) {
      setError(err);
      setBusy(false);
    }
  }

  return (
    <div className="inline-form">
      <button className="btn btn-primary" onClick={() => void start()} disabled={busy}>
        {busy ? t('components.installing') : label}
      </button>
      {job && busy && <span className="muted">{job.status} · {job.progress ?? 0}%</span>}
      <ErrorBox error={error} />
    </div>
  );
}
