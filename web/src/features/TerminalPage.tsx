import { useEffect, useRef, useState } from 'react';
import { Terminal } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import '@xterm/xterm/css/xterm.css';
import { api, basePath } from '../api/client';
import { useApp } from '../app/context';
import { ErrorBox, PageHeader } from '../components/ui';

interface TerminalSession { session_id: string; host_id: string; ws_url: string }

export function TerminalPage() {
  const { t } = useApp();
  const containerRef = useRef<HTMLDivElement | null>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const wsRef = useRef<WebSocket | null>(null);
  const sessionRef = useRef<string | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [active, setActive] = useState(false);
  const [status, setStatus] = useState('disconnected');
  const [exitInfo, setExitInfo] = useState('');

  useEffect(() => {
    if (!containerRef.current || termRef.current) return;
    const term = new Terminal({
      cursorBlink: true,
      fontSize: 13,
      fontFamily: 'ui-monospace, SFMono-Regular, Menlo, Consolas, monospace',
      theme: { background: '#0f172a', foreground: '#e2e8f0' },
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(containerRef.current);
    fit.fit();
    termRef.current = term;
    fitRef.current = fit;
    const onResize = () => {
      try { fit.fit(); } catch { /* ignore */ }
      const ws = wsRef.current;
      if (ws && ws.readyState === WebSocket.OPEN) {
        ws.send(JSON.stringify({ type: 'resize', cols: term.cols, rows: term.rows }));
      }
    };
    window.addEventListener('resize', onResize);
    return () => {
      window.removeEventListener('resize', onResize);
      wsRef.current?.close();
      term.dispose();
      termRef.current = null;
    };
  }, []);

  async function open() {
    setError(null);
    try {
      const term = termRef.current;
      if (!term) return;
      try { fitRef.current?.fit(); } catch { /* ignore */ }
      const session = await api<TerminalSession>('/terminal/sessions', {
        method: 'POST',
        body: JSON.stringify({ host_id: 'local', cols: term.cols, rows: term.rows }),
      });
      setExitInfo('');
      sessionRef.current = session.session_id;
      const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
      const ws = new WebSocket(`${proto}//${location.host}${basePath}${session.ws_url}`);
      ws.binaryType = 'arraybuffer';
      wsRef.current = ws;
      setStatus('connecting');
      ws.onopen = () => {
        setStatus('connected');
        setActive(true);
        ws.send(JSON.stringify({ type: 'resize', cols: term.cols, rows: term.rows }));
      };
      ws.onmessage = (ev) => {
        if (ev.data instanceof ArrayBuffer) {
          term.write(new Uint8Array(ev.data));
        } else if (typeof ev.data === 'string') {
          try {
            const msg = JSON.parse(ev.data);
            if (msg.type === 'exit') {
              const reason = msg.reason ? String(msg.reason) : 'closed';
              term.writeln(`\r\n[process exited: ${reason}]`);
              setExitInfo(`exit: ${reason}${msg.code !== undefined ? ` (code ${msg.code})` : ''}`);
              setStatus('disconnected');
              setActive(false);
            } else if (msg.type === 'error') {
              setExitInfo(`error: ${msg.code || msg.type}${msg.detail ? ` - ${msg.detail}` : ''}`);
            }
          } catch { /* ignore */ }
        }
      };
      ws.onclose = () => {
        setStatus('disconnected');
        setActive(false);
      };
      ws.onerror = () => {
        setError(new Error('WebSocket connection error'));
        setStatus('disconnected');
      };
      term.onData((data) => {
        if (ws.readyState === WebSocket.OPEN) {
          ws.send(new TextEncoder().encode(data));
        }
      });
    } catch (err) {
      setError(err);
    }
  }

  async function close() {
    wsRef.current?.close();
    wsRef.current = null;
    if (sessionRef.current) {
      try { await api(`/terminal/sessions/${sessionRef.current}`, { method: 'DELETE' }); } catch { /* ignore */ }
      sessionRef.current = null;
    }
    termRef.current?.reset();
    setActive(false);
    setStatus('disconnected');
  }

  return (
    <>
      <PageHeader
        title={t('terminal.title')}
        actions={
          <>
            <span className="muted">{status}</span>
            <button className="btn btn-primary" onClick={() => void open()} disabled={active}>{t('terminal.open')}</button>
            <button className="btn" onClick={() => void close()} disabled={!active}>{t('terminal.close')}</button>
          </>
        }
      />
      <ErrorBox error={error} />
      {exitInfo && <div className="muted mono">{exitInfo}</div>}
      <div className="terminal-wrap">
        <div ref={containerRef} className="terminal-box" />
      </div>
    </>
  );
}
