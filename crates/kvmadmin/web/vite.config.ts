import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

export default defineConfig({
  plugins: [react()],
  build: {
    // サーバーは、1つのディレクトリーにあるファイルだけを読む
    assetsDir: '',
    // 埋め込んだ画像は、サーバーの決まり(CSP)で表示されない
    assetsInlineLimit: 0,
    chunkSizeWarningLimit: 2048,
    license: { fileName: 'licenses.md' }
  }
});
