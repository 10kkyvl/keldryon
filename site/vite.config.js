import { defineConfig } from 'vite';
import { sveltekit } from '@sveltejs/kit/vite';
import adapter from '@sveltejs/adapter-static';
import { checkClientLicenses } from './notices.mjs';
import { base } from './src/lib/paths.js';

export default defineConfig({
  plugins: [
    checkClientLicenses,
    sveltekit({
      prerender: {
        entries: ['*', '/', '/ru/', '/docs/install-ru/', '/search.json', '/ru/search.json']
      },
      files: { assets: 'generated' },
      adapter: adapter({ strict: true }),
      paths: { base, relative: false }
    })
  ]
});
