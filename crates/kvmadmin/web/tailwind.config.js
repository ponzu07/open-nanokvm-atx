/** @type {import('tailwindcss').Config} */
export default {
  content: ['./index.html', './src/**/*.{ts,tsx}'],
  // web/と同じく、Ant Designの見た目に手を付けない
  corePlugins: { preflight: false }
};
