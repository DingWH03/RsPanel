export interface ApiProblem {
  type?: string;
  title?: string;
  status?: number;
  detail?: string;
  code?: string;
  host_id?: string;
  request_id?: string;
  errors?: Array<{ field: string; code: string; message: string }>;
}

export const basePath = (() => {
  const meta = typeof document !== 'undefined' ? document.querySelector('meta[name="rspanel-base"]')?.getAttribute('content') : '';
  return meta && meta.startsWith('/') ? meta.replace(/\/+$/, '') : '';
})();

export function apiUrl(path: string): string {
  return `${basePath}/api/v1${path}`;
}

let csrfToken = '';
let onUnauthorized: (() => void) | null = null;

export function setCsrfToken(token: string) {
  csrfToken = token;
}

export function getCsrfToken() {
  return csrfToken;
}

export function setUnauthorizedHandler(handler: (() => void) | null) {
  onUnauthorized = handler;
}

export async function refreshCsrf(): Promise<string> {
  const resp = await fetch(apiUrl('/auth/csrf'), { credentials: 'include' });
  if (!resp.ok) throw await toProblem(resp);
  const data = (await resp.json()) as { csrf_token: string };
  csrfToken = data.csrf_token;
  return csrfToken;
}

export class ApiError extends Error {
  problem: ApiProblem;
  status: number;
  constructor(problem: ApiProblem, status: number) {
    super(problem.detail || problem.title || `HTTP ${status}`);
    this.problem = problem;
    this.status = status;
  }
}

async function toProblem(resp: Response): Promise<ApiError> {
  let problem: ApiProblem = { status: resp.status, title: resp.statusText, detail: resp.statusText };
  try {
    const body = await resp.json();
    if (body && typeof body === 'object') problem = body as ApiProblem;
  } catch {
    // non-JSON error body
  }
  if (!problem.request_id) {
    const rid = resp.headers.get('x-request-id');
    if (rid) problem.request_id = rid;
  }
  if (resp.status === 401 && !location.pathname.startsWith('/login') && !location.pathname.startsWith('/setup')) {
    onUnauthorized?.();
  }
  return new ApiError(problem, resp.status);
}

const CSRF_EXEMPT_PATHS = new Set(['/auth/login', '/auth/setup']);

export async function api<T>(path: string, init: RequestInit = {}): Promise<T> {
  const method = (init.method || 'GET').toUpperCase();
  const headers = new Headers(init.headers);
  if (init.body && !(init.body instanceof FormData) && !(init.body instanceof Blob) && !headers.has('Content-Type')) {
    headers.set('Content-Type', 'application/json');
  }
  if (!['GET', 'HEAD', 'OPTIONS'].includes(method) && !CSRF_EXEMPT_PATHS.has(path)) {
    if (!csrfToken) await refreshCsrf();
    headers.set('X-Rspanel-CSRF', csrfToken);
  }
  const resp = await fetch(apiUrl(path), { ...init, method, headers, credentials: 'include' });
  if (!resp.ok) throw await toProblem(resp);
  if (resp.status === 204) return undefined as T;
  return (await resp.json()) as T;
}

export function qs(params: Record<string, string | number | boolean | undefined>): string {
  const sp = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v !== undefined && v !== '') sp.set(k, String(v));
  }
  const s = sp.toString();
  return s ? `?${s}` : '';
}
