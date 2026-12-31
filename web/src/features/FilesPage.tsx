import { useCallback, useEffect, useState } from 'react';
import { api, apiUrl, qs } from '../api/client';
import { useApp } from '../app/context';
import { Card, Empty, ErrorBox, PageHeader, Table } from '../components/ui';
import { formatBytes, formatTs } from '../lib/format';
import { promptDialog } from '../components/confirm';

interface FileEntry { name: string; path: string; kind: string; size: number; mode: number; mtime_ms: number; symlink_target?: string | null }
interface FileList { path: string; items: FileEntry[]; truncated: boolean }
interface ReadResp { path: string; size: number; content_base64: string }

function parentPath(p: string): string {
  const trimmed = p.replace(/\/+$/, '');
  const idx = trimmed.lastIndexOf('/');
  return idx <= 0 ? '/' : trimmed.slice(0, idx);
}

function decodeBase64Text(b64: string): string {
  const bin = atob(b64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i += 1) bytes[i] = bin.charCodeAt(i);
  return new TextDecoder().decode(bytes);
}

export function FilesPage() {
  const { t } = useApp();
  const [path, setPath] = useState('/');
  const [list, setList] = useState<FileList | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [editing, setEditing] = useState<{ path: string; content: string; etag: string } | null>(null);
  const [newDir, setNewDir] = useState('');
  const [message, setMessage] = useState('');

  const load = useCallback(async (target: string) => {
    setError(null);
    try {
      const data = await api<FileList>(`/files/list${qs({ path: target, host_id: 'local' })}`);
      setList(data);
      setPath(data.path);
    } catch (err) {
      setError(err);
    }
  }, []);

  useEffect(() => { void load('/'); }, [load]);

  async function openFile(entry: FileEntry) {
    if (entry.kind === 'dir') { void load(entry.path); return; }
    if (entry.kind !== 'file') return;
    setError(null);
    try {
      const [read, stat] = await Promise.all([
        api<ReadResp>(`/files/read${qs({ path: entry.path, host_id: 'local' })}`),
        api<{ etag: string }>(`/files/stat${qs({ path: entry.path, host_id: 'local' })}`),
      ]);
      setEditing({ path: read.path, content: decodeBase64Text(read.content_base64), etag: stat.etag });
    } catch (err) {
      setError(err);
    }
  }

  async function saveFile() {
    if (!editing) return;
    setError(null);
    try {
      await api(`/files/content${qs({ path: editing.path, host_id: 'local', expected_etag: editing.etag })}`, {
        method: 'PUT',
        body: new TextEncoder().encode(editing.content),
      });
      setMessage(t('common.success'));
      const stat = await api<{ etag: string }>(`/files/stat${qs({ path: editing.path, host_id: 'local' })}`);
      setEditing({ ...editing, etag: stat.etag });
      void load(path);
    } catch (err) {
      setError(err);
    }
  }

  async function uploadFile(file: File) {
    const target = path === '/' ? `/${file.name}` : `${path}/${file.name}`;
    setError(null);
    try {
      await api(`/files/content${qs({ path: target, host_id: 'local' })}`, { method: 'PUT', body: file });
      setMessage(`${file.name} ✓`);
      void load(path);
    } catch (err) {
      setError(err);
    }
  }

  async function mkdir() {
    if (!newDir.trim()) return;
    const target = path === '/' ? `/${newDir.trim()}` : `${path}/${newDir.trim()}`;
    try {
      await api('/files/mkdir', { method: 'POST', body: JSON.stringify({ path: target, parents: true }) });
      setNewDir('');
      void load(path);
    } catch (err) {
      setError(err);
    }
  }

  async function remove(entry: FileEntry) {
    const confirmName = await promptDialog({
      title: t('files.remove'),
      message: t('files.deleteConfirmPrompt'),
      label: entry.name,
      placeholder: entry.name,
      danger: true,
      confirmLabel: t('files.remove'),
    });
    if (!confirmName) return;
    try {
      await api('/files/remove', { method: 'POST', body: JSON.stringify({ path: entry.path, recursive: entry.kind === 'dir', confirm_name: confirmName }) });
      void load(path);
    } catch (err) {
      setError(err);
    }
  }

  async function archiveEntry(entry: FileEntry) {
    setError(null);
    try {
      const destination = `${entry.path}.tar.gz`;
      await api('/files/archive', {
        method: 'POST',
        body: JSON.stringify({ host_id: 'local', paths: [entry.path], destination }),
      });
      setMessage(`${t('files.archived')}: ${destination}`);
      void load(path);
    } catch (err) { setError(err); }
  }

  async function extractEntry(entry: FileEntry) {
    setError(null);
    try {
      const destination = entry.path.replace(/\.tar\.gz$/, '') || `${entry.path}.extracted`;
      await api('/files/extract', {
        method: 'POST',
        body: JSON.stringify({ host_id: 'local', archive: entry.path, destination }),
      });
      setMessage(`${t('files.extracted')}: ${destination}`);
      void load(path);
    } catch (err) { setError(err); }
  }

  async function download(entry: FileEntry) {
    try {
      const resp = await fetch(apiUrl(`/files/content${qs({ path: entry.path, host_id: 'local' })}`), { credentials: 'include' });
      if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
      const blob = await resp.blob();
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = entry.name;
      a.click();
      URL.revokeObjectURL(url);
    } catch (err) {
      setError(err);
    }
  }

  return (
    <>
      <PageHeader
        title={t('files.title')}
        actions={
          <>
            <input aria-label={t('files.path')} value={path} onChange={(e) => setPath(e.target.value)} onKeyDown={(e) => { if (e.key === 'Enter') void load(path); }} />
            <button className="btn" onClick={() => void load(path)}>{t('common.refresh')}</button>
          </>
        }
      />
      <ErrorBox error={error} />
      {message && <div className="alert alert-ok">{message}</div>}
      <Card
        actions={
          <div className="inline-form">
            <input placeholder={t('files.newDir')} value={newDir} onChange={(e) => setNewDir(e.target.value)} />
            <button className="btn" onClick={() => void mkdir()}>{t('files.newDir')}</button>
            <label className="btn">
              {t('files.upload')}
              <input type="file" hidden onChange={(e) => { const f = e.target.files?.[0]; if (f) void uploadFile(f); e.currentTarget.value = ''; }} />
            </label>
          </div>
        }
      >
        {list ? (
          <>
            <Table head={['Name', 'Type', 'Size', 'Mode', 'Modified', '']}>
              {path !== '/' && (
                <tr>
                  <td><button className="link-btn" onClick={() => void load(parentPath(path))}>..</button></td>
                  <td>dir</td><td></td><td></td><td></td><td></td>
                </tr>
              )}
              {list.items.length === 0 && <tr><td colSpan={6}><Empty /></td></tr>}
              {list.items.map((entry) => (
                <tr key={entry.path}>
                  <td>
                    <button className="link-btn" onClick={() => void openFile(entry)}>
                      {entry.kind === 'dir' ? '📁' : '📄'} {entry.name}
                    </button>
                  </td>
                  <td>{entry.kind}</td>
                  <td>{entry.kind === 'dir' ? '-' : formatBytes(entry.size)}</td>
                  <td className="mono">{entry.mode.toString(8).padStart(4, '0')}</td>
                  <td>{formatTs(entry.mtime_ms)}</td>
                  <td className="row-actions">
                    {entry.kind === 'file' && <button className="btn btn-sm" onClick={() => void download(entry)}>{t('files.download')}</button>}
                    <button className="btn btn-sm" onClick={() => void archiveEntry(entry)}>{t('files.archive')}</button>
                    {entry.kind === 'file' && entry.name.endsWith('.tar.gz') && (
                      <button className="btn btn-sm" onClick={() => void extractEntry(entry)}>{t('files.extract')}</button>
                    )}
                    <button className="btn btn-sm btn-danger" onClick={() => void remove(entry)}>{t('files.remove')}</button>
                  </td>
                </tr>
              ))}
            </Table>
            {list.truncated && <div className="muted">List truncated</div>}
          </>
        ) : (
          <div className="muted">{t('common.loading')}</div>
        )}
      </Card>
      {editing && (
        <Card
          title={editing.path}
          actions={
            <div className="inline-form">
              <button className="btn btn-primary" onClick={() => void saveFile()}>{t('files.save')}</button>
              <button className="btn" onClick={() => setEditing(null)}>{t('common.cancel')}</button>
            </div>
          }
        >
          <textarea className="code-editor" value={editing.content} onChange={(e) => setEditing({ ...editing, content: e.target.value })} rows={18} spellCheck={false} />
          <div className="muted">ETag: {editing.etag}</div>
        </Card>
      )}
    </>
  );
}
