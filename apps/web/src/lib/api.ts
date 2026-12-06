// Typed API client. The browser talks to the API relative to the origin:
// in dev the vite server proxies /api → the API server (see vite.config.ts);
// in production the same origin serves both (SvelteKit + API behind the same
// gateway).
export class ApiError extends Error {
  status: number;
  code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.status = status;
    this.code = code;
    this.name = 'ApiError';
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

  if (response.status === 401) {
    // Token rejected — drop it so the UI can fall back to logged-out state.
    clearStoredToken();
    throw new ApiError(401, 'unauthorized', 'Session expired — please sign in again');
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
    throw new ApiError(response.status, code, message);
  }

  return parsed as T;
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

