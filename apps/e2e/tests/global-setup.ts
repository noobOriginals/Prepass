// Fail fast with a clear message when the stack isn't running — the suite
// drives a REAL deployment, so a silent connection-refused storm would be
// an opaque failure. `make e2e` brings the stack up itself; running
// `pnpm --dir apps/e2e test` directly requires a stack (make deploy-up).
const BASE_URL = process.env.E2E_BASE_URL ?? 'http://127.0.0.1:8080';

export default async function globalSetup(): Promise<void> {
  try {
    const res = await fetch(`${BASE_URL}/health/ready`, { signal: AbortSignal.timeout(5_000) });
    if (!res.ok) {
      throw new Error(`GET /health/ready → HTTP ${res.status}`);
    }
  } catch (e) {
    throw new Error(
      `Prepass stack not reachable at ${BASE_URL} (${e instanceof Error ? e.message : String(e)}).\n` +
        'Start it with `make e2e` (full lifecycle) or `make deploy-up` first.'
    );
  }
}