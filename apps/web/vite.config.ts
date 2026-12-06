import { sveltekit } from '@sveltejs/kit/vite';
import adapter from '@sveltejs/adapter-node';
import { defineConfig } from 'vite';

// In dev, the frontend proxies /api → the API server so the browser only
// ever talks to the same origin. In production the same gateway serves both.
// The API server address in dev. Override in .env (or pass --mode) if you run it elsewhere.
const API_ORIGIN = 'http://127.0.0.1:8080';

export default defineConfig({
  plugins: [sveltekit({ adapter: adapter() })],
  server: {
    proxy: {
      '/api': {
        target: API_ORIGIN,
        changeOrigin: true
      }
    }
  }
});
