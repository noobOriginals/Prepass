// Typed API client. The browser talks to the API relative to the origin:
// in dev the vite server proxies /api → the API server (see vite.config.ts);
// in production the same origin serves both (SvelteKit + API behind the same
// gateway).
import type { LintFinding } from '#lib/types';

export class ApiError extends Error {
  status: number;
  code: string;
  /** Phase 20: structured quality-lint findings — present when the API
   * rejected the action with `lint_failed` (400). Absent otherwise. */
  findings?: LintFinding[];

  constructor(status: number, code: string, message: string, findings?: LintFinding[]) {
    super(message);
    this.status = status;
    this.code = code;
    this.name = 'ApiError';
    if (findings && findings.length > 0) this.findings = findings;
  }
}

const TOKEN_KEY = 'prepass.token';

export function getToken(): string | null {
  if (typeof localStorage === 'undefined') return null;
  return localStorage.getItem(TOKEN_KEY);
}

export function setStoredToken(token: string): void {
  localStorage.setItem(TOKEN_KEY, token);
}

export function clearStoredToken(): void {
  localStorage.removeItem(TOKEN_KEY);
}

interface RequestOptions {
  method?: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE';
  body?: unknown;
  token?: string | null;
}

// Shared request core: headers, error normalization, 401 handling.
async function request<T>(
  path: string,
  init: RequestInit,
  token: string | null
): Promise<T> {
  const headers = new Headers(init.headers);
  if (token) headers.set('Authorization', `Bearer ${token}`);

  let response: Response;
  try {
    response = await fetch(`/api${path}`, { ...init, headers });
  } catch (e) {
    throw new ApiError(0, 'network_error', `Could not reach the API: ${String(e)}`);
  }

  const text = await response.text();
  let parsed: unknown = null;
  if (text) {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = text;
    }
  }

  if (!response.ok) {
    const message =
      parsed && typeof parsed === 'object' && 'error' in parsed
        ? (parsed as { error?: { message?: string } }).error?.message ?? response.statusText
        : typeof parsed === 'string'
          ? parsed
          : response.statusText;
    const code =
      parsed && typeof parsed === 'object' && 'error' in parsed
        ? (parsed as { error?: { code?: string } }).error?.code ?? 'error'
        : 'error';

    if (response.status === 401) {
      // Token rejected — drop it so the UI can fall back to logged-out
      // state. When the request actually carried a token, the session died
      // mid-use (password change / admin reset / expiry): send the user to
      // the login page with the current path and a "session expired"
      // reason (Phase 10). Requests made while logged out (token === null,
      // e.g. the login form itself) must NOT redirect — that would loop.
      clearStoredToken();
      if (token) redirectToLoginOnExpiredSession();
    }

    // Phase 20: lint_failed (400) responses carry structured findings next
    // to the error envelope — parse them so the UI can render the block.
    const findings =
      parsed && typeof parsed === 'object' && 'findings' in parsed
        ? (parsed as { findings?: LintFinding[] }).findings
        : undefined;

    throw new ApiError(response.status, code, message, findings);
  }

  return parsed as T;
}

// Session-expired redirect: /login?next=<current-path>&reason=expired.
// `next` is validated back on the login page (in-app relative paths only —
// no open redirect). A full navigation is deliberate: it guarantees a
// clean logged-out state everywhere after the token was dropped.
//
// Page-level `catch { goto('/login') }` handlers must check
// [`isSessionRedirectStarted`] first — once this flag is set, the full
// navigation is under way and a client-side goto would race it (and could
// drop the `next`/`reason` params).
let sessionRedirectStarted = false;

export function isSessionRedirectStarted(): boolean {
  return sessionRedirectStarted;
}

function redirectToLoginOnExpiredSession(): void {
  if (typeof window === 'undefined') return;
  const { pathname, search } = window.location;
  if (pathname === '/login' || pathname.startsWith('/login/')) return;
  sessionRedirectStarted = true;
  const next = encodeURIComponent(pathname + search);
  window.location.assign(`/login?next=${next}&reason=expired`);
}

interface FormOptions {
  method?: 'POST' | 'PUT';
  token?: string | null;
}

// Multipart form posts (source uploads). The browser sets the multipart
// boundary itself — do not set Content-Type.
export async function apiForm<T>(path: string, formData: FormData, options: FormOptions = {}): Promise<T> {
  const token = options.token === undefined ? getToken() : options.token;
  return request<T>(
    path,
    { method: options.method ?? 'POST', body: formData },
    token
  );
}

export async function api<T>(path: string, options: RequestOptions = {}): Promise<T> {
  const token = options.token === undefined ? getToken() : options.token;
  const headers: Record<string, string> = {};
  if (options.body !== undefined) {
    headers['Content-Type'] = 'application/json';
  }
  return request<T>(
    path,
    {
      method: options.method ?? 'GET',
      headers,
      body: options.body !== undefined ? JSON.stringify(options.body) : undefined
    },
    token
  );
}

