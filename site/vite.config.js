import { defineConfig } from 'vite';
import { sveltekit } from '@sveltejs/kit/vite';
import adapter from '@sveltejs/adapter-static';
import { base } from './src/lib/paths.js';

export default defineConfig({
  plugins: [
    sveltekit({
      files: { assets: 'generated' },
      adapter: adapter({ strict: true }),
      paths: { base, relative: false }
    })
  ]
});
