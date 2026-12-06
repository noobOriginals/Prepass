import { sveltekit } from '@sveltejs/kit/vite';
import adapter from '@sveltejs/adapter-static';
import { defineConfig } from 'vite';

// In dev, the SvelteKit dev server proxies /api → the API server so the
// browser only ever talks to the same origin (see dev proxy below).
// In production the API server serves the built SPA at / (adapter-static
// fallback), so the same origin serves both the UI and /api — no gateway
// needed.
const API_ORIGIN = 'http://127.0.0.1:8080';

export default defineConfig({
  plugins: [
    sveltekit({
      adapter: adapter({ fallback: 'index.html' })
    })
  ],
  server: {
    proxy: {
      '/api': {
        target: API_ORIGIN,
        changeOrigin: true
      }
    }
  }
});
