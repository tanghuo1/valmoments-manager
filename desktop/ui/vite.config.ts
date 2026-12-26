import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

export default defineConfig({
  plugins: [svelte()],
  clearScreen: false,
  server: { port: 5173, strictPort: true },
  build: {
    target: 'chrome110',
    outDir: 'dist',
    emptyOutDir: true,
    sourcemap: false,
    // 时间线、模板、设置按需加载
    rollupOptions: { output: { manualChunks: undefined } },
  },
  test: { environment: 'node', include: ['src/**/*.test.ts'] },
});
