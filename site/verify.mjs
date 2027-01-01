import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync, readdirSync, lstatSync } from 'node:fs';
import { guides, methods, skills, version } from './src/lib/server/content.js';
import { base, origin, operation, root } from './src/lib/paths.js';
import { notices } from './notices.mjs';

assert(readFileSync('build/notices.txt', 'utf8') === notices(), 'Incorrect notices.txt');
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

const legacy = base + '/docs/install-ru/';
assert(
  html.get(legacy)?.includes('url=' + root(true) + '/docs/install/'),
  'Legacy Russian entry is missing'
);
html.delete(legacy);
const russian = (url) => url.startsWith(root(true) + '/');
function prose(text, ru, source) {
  const foreign = ru
    ? /\b(the|when|using|guide|search|example|player|send|copy|run|then|your|download|request|choose|server|session|members|start|sign|responses?|first|return|API reference|view source)\b/i
    : /[А-ЯЁа-яё]/;
  const plain = text.replace(/keldryon-\w+/g, ' ').replace(/\b[\w-]+(?:[./_][\w-]+)+\b/g, '');
  const leak = plain.match(foreign);
  assert(!leak, 'Language leak on ' + source + ' near ' + leak?.[0]);
}
for (const [path, content] of html) {
  assert(content.includes(`href="${base}/notices.txt"`), 'Missing credits link on ' + path);
  const ru = russian(path);
  const other = root(!ru) + path.slice(root(ru).length);
  assert(html.has(other), 'Missing language pair ' + path);
  assert(
    content.includes('<html lang="' + (ru ? 'ru' : 'en') + '"') &&
      content.includes('<h1') &&
      content.includes('v' + version),
    'Missing page content ' + path
  );
  assert(content.includes('href="' + origin + other + '"'), 'Missing alternate ' + path);
  const visible = content
    .replace(/<(script|style|pre|code|svg)\b[^>]*>[\s\S]*?<\/\1>/g, ' ')
    .replace(/<[^>]*>/g, ' ');
  prose(visible, ru, path);
  for (const [, href] of content.matchAll(/\s(?:href|src)="([^"]+)"/g)) check(href, path);
  for (const [tag, href] of content.matchAll(/<a\s[^>]*?href="([^"]+)"[^>]*>/g)) {
    const url = new URL(href, origin + path);
    if (url.origin !== origin || !html.has(url.pathname)) continue;
    if (tag.includes('hreflang=')) assert.equal(url.pathname, other);
    else assert.equal(russian(url.pathname), ru, 'Cross-language link ' + href + ' on ' + path);
  }
}
for (const ru of [false, true]) {
  const prefix = ru ? 'ru/' : '';
  const index = JSON.parse(readFileSync('build/' + prefix + 'search.json', 'utf8'));
  for (const entry of index) {
    check(entry.url, 'search');
    assert.equal(russian(entry.url), ru, 'Cross-language result ' + entry.url);
    prose(entry.title, ru, entry.url);
  }
  const urls = [...guides(ru), ...skills(ru)]
    .map((p) => p.url)
    .concat(methods.map((m) => operation(m.name, ru)));
  for (const url of urls) {
    check(url, 'manifest');
    assert(
      index.some((e) => e.url === url),
      'Not searchable: ' + url
    );
  }
  for (const s of skills(ru)) {
    assert.equal(readFileSync('build/' + prefix + s.file, 'utf8'), s.raw);
    for (const [href] of s.raw.matchAll(/https:\/\/10kkyvl\.github\.io\/[^)\s]+/g)) {
      check(href, s.file);
      assert.equal(russian(new URL(href).pathname), ru);
    }
  }
  for (const name of ['llms.txt', 'llms-full.txt', 'skills.zip'])
    assert(files.has(root(ru) + '/' + name));
}
for (const name of ['sitemap.xml', 'notices.txt', 'valley.png', 'valley-night.png'])
  assert(files.has(base + '/' + name));
// Check emitted bytes independently of the installed npm files.
const fonts = new Map([
  ['display.woff2', 'c30bc6cc905be1746eb304524379c51ce0469e18e65ff848a4ed0826b8bfc88e'],
  ['manrope-latin', '8f0d4877beac82c6ff9ebc3ea7192e5e711aec7dd6dce36fb82f1461544c4a46'],
  ['manrope-cyrillic', 'b287fa8950a9aea1449d095c51ff15270517acad8397b4ccfa273932628426b5']
]);
for (const url of files) {
  if (!/\.(woff2?|ttf|otf|eot)$/i.test(url)) continue;
  const data = readFileSync('build' + url.slice(base.length));
  const digest = createHash('sha256').update(data).digest('hex');
  const id = url.split('/').at(-1).split('-wght-normal.')[0];
  assert.equal(digest, fonts.get(id), 'Review font and its license for ' + url);
  fonts.delete(id);
}
assert.equal(fonts.size, 0, 'Missing reviewed fonts');
console.log(
  `Verified ${html.size} pages in two languages, ${guides().length} guide entries, ${methods.length} RPCs and ${skills().length} skills per language`
);
