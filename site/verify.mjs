import assert from 'node:assert/strict';
import { readFileSync, readdirSync, lstatSync } from 'node:fs';
import { guides, methods, skills, version } from './src/lib/server/content.js';
import { base, origin } from './src/lib/paths.js';

const files = new Set();
const html = new Map();
for (const path of readdirSync('build', { recursive: true })) {
  const stat = lstatSync('build/' + path);
  assert(!stat.isSymbolicLink() && !path.startsWith('.'), 'Unexpected site entry');
  if (stat.isDirectory()) continue;
  assert(stat.isFile() && stat.nlink === 1 && !path.endsWith('.map'), 'Unexpected output');
  const url = base + '/' + path.replace(/index\.html$/, '');
  files.add(url);
  if (path.endsWith('.html')) html.set(url, readFileSync('build/' + path, 'utf8'));
}
function check(href, source) {
  const url = new URL(href, origin + source);
  if (url.origin !== origin) {
    assert.equal(url.protocol, 'https:');
    return;
  }
  const path = decodeURIComponent(url.pathname);
  assert(files.has(path), `Missing ${path} from ${source}`);
  if (url.hash && html.has(path)) {
    const id = decodeURIComponent(url.hash.slice(1));
    assert(html.get(path).includes(`id="${id}"`), `Missing ${href} from ${source}`);
  }
}

for (const [path, content] of html) {
  assert(content.includes('<h1') && content.includes('v' + version), 'Missing page content ' + path);
  for (const [, href] of content.matchAll(/\s(?:href|src)="([^"]+)"/g)) check(href, path);
}
const index = JSON.parse(readFileSync('build/search.json', 'utf8'));
for (const entry of index) check(entry.url, 'search');
for (const page of [...guides, ...methods, ...skills]) {
  check(page.url, 'manifest');
  assert(
    index.some((e) => e.url === page.url),
    'Not searchable: ' + page.url
  );
}
for (const s of skills) {
  assert.equal(readFileSync('build/' + s.file, 'utf8'), s.raw);
  for (const [href] of s.raw.matchAll(/https:\/\/10kkyvl\.github\.io\/[^)\s]+/g)) check(href, s.file);
}
for (const name of [
  'llms.txt',
  'llms-full.txt',
  'sitemap.xml',
  'notices.txt',
  'valley.png',
  'valley-night.png',
  'skills.zip'
]) {
  assert(files.has(base + '/' + name));
}
console.log(
  `Verified ${html.size} pages, ${guides.length} guide entries, ${methods.length} RPCs and ${skills.length} skills`
);
