import { afterEach, describe, expect, it, vi } from 'vitest';
import { api } from './client';

describe('api CSRF handling', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('does not require an existing session to post login or setup', async () => {
    const fetchMock = vi.fn<(input: RequestInfo | URL, init?: RequestInit) => Promise<Response>>(async () => new Response(JSON.stringify({ ok: true }), {
      status: 200,
      headers: { 'Content-Type': 'application/json' },
    }));
    vi.stubGlobal('fetch', fetchMock);

    await api('/auth/login', { method: 'POST', body: JSON.stringify({ username: 'a', password: 'b' }) });
    await api('/auth/setup', { method: 'POST', body: JSON.stringify({ token: 't' }) });

    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(String(fetchMock.mock.calls[0][0])).toContain('/api/v1/auth/login');
    expect(String(fetchMock.mock.calls[1][0])).toContain('/api/v1/auth/setup');
    for (const call of fetchMock.mock.calls) {
      const headers = new Headers(call[1]?.headers);
      expect(headers.has('X-Rspanel-CSRF')).toBe(false);
    }
  });
});
