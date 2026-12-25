import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

export default defineConfig({
  plugins: [svelte()],
  // Relative, so that dist/ works from tauri://, http://tauri.localhost and a plain folder.
  base: './',
  clearScreen: false,
  // The browser stand-in for the engine is for development and tests only.
  define: { __MOCK__: JSON.stringify(process.env.VITE_MOCK !== '0') },
  server: { port: 1420, strictPort: true, host: process.env.TAURI_DEV_HOST || '127.0.0.1' },
  preview: { port: 1420, strictPort: true },
  build: {
    outDir: 'dist',
    target: 'es2022',
    // Everything the page needs must be a file: the shell runs with a CSP without 'unsafe-inline' or data: scripts.
    assetsInlineLimit: 0,
    modulePreload: { polyfill: false },
    reportCompressedSize: true,
  },
});
