// Auth helpers — token storage + auth API calls.
import type { AuthResponse, AuthUser } from './types';
import { api, getToken, setStoredToken, clearStoredToken } from './api';

export { getToken, setStoredToken as setToken, clearStoredToken as clearToken };

export async function me(): Promise<AuthUser> {
  return api<AuthUser>('/me');
}

export async function register(email: string, password: string, handle: string): Promise<AuthUser> {
  const res = await api<AuthResponse>('/auth/register', {
    method: 'POST',
    body: { email, password, handle },
    token: null
  });
  setStoredToken(res.token);
  return res.user;
}

export async function login(email: string, password: string): Promise<AuthUser> {
  const res = await api<AuthResponse>('/auth/login', {
    method: 'POST',
    body: { email, password },
    token: null
  });
  setStoredToken(res.token);
  return res.user;
}

export function signOut(): void {
  clearStoredToken();
}
