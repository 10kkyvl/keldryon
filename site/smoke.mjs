// Exercise the production bundle under its project path, including direct deep links.
import { chromium } from 'playwright-core';
import { preview } from 'vite';
import assert from 'node:assert/strict';
import { base, origin } from './src/lib/paths.js';
import { methods, skills } from './src/lib/server/content.js';

const live = process.argv.includes('--published');
const server = live ? null : await preview({ preview: { host: '127.0.0.1', port: 0 } });
const host = live ? origin : 'http://127.0.0.1:' + server.httpServer.address().port;
const browser = await chromium.launch({ channel: 'chrome', headless: true });
try {
  const context = await browser.newContext({
    permissions: ['clipboard-read', 'clipboard-write'],
    reducedMotion: 'reduce',
    viewport: { width: 1350, height: 820 }
  });
  const page = await context.newPage();
  page.setDefaultTimeout(10000);
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('response', (r) => {
    if (r.status() >= 400) errors.push(r.status() + ' ' + r.url());
  });
  async function open(path) {
    await page.goto(host + base + path, { waitUntil: 'networkidle' });
    assert(
      await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth),
      'Overflow on ' + path
    );
  }
  const button = (name) => page.getByRole('button', { name, exact: true });
  const copied = () => page.evaluate(() => navigator.clipboard.readText());
  await open('/');
  const theme = () => page.locator('html').getAttribute('data-theme');
  assert.equal(await theme(), 'dark');
  assert(
    (await page.locator('.landscape').evaluate((el) => getComputedStyle(el).backgroundImage)).includes(
      'valley-night.png'
    )
  );
  await button('Switch to light theme').click();
  assert.equal(await theme(), 'light');
  await open('/docs/install/');
  assert.equal(await theme(), 'light');
  await button('Switch to dark theme').click();
  await open('/');
  assert.equal(await theme(), 'dark');
  await button('Play room demo').click();
  await button('Replay message').waitFor();
  assert.equal(await page.locator('.bubble').textContent(), 'hello');
  await button('Arena').click();
  await button('Copy').click();
  assert((await copied()).includes('tools/arena.py'));
  await page.getByText('Get started', { exact: true }).click();
  await page.locator('[data-copy]').first().click();
  assert((await copied()).includes('cargo run --locked -- demo'));
  await page.keyboard.press('Control+k');
  await page.getByLabel('Search query').fill('match.move');
  await page.locator('.hits a').first().getByText('match.move', { exact: true }).waitFor();
  await page.keyboard.press('Enter');
  await page.waitForURL(host + base + '/api/match.move/');
  assert.equal(await page.locator('h1').textContent(), 'match.move');
  const shape = await page.locator('.snippet pre').first().textContent();
  assert.deepEqual(JSON.parse(shape), methods.find((m) => m.name === 'match.move').schema.input);
  await page.getByLabel('Filter operations').fill('auth.login');
  await page.locator('aside a').getByText('auth.login', { exact: true }).click();
  await page.waitForURL(host + base + '/api/auth.login/');
  await open('/skills/');
  const download = page.waitForEvent('download');
  await page.getByText('Download all', { exact: true }).click();
  assert.equal((await download).suggestedFilename(), 'skills.zip');
  await button('Copy skill').first().click();
  assert.equal(await copied(), skills[0].raw);
  await page.setViewportSize({ width: 375, height: 810 });
  await open('/');
  await button('Menu').click();
  await page.getByRole('navigation').getByText('Docs', { exact: true }).click();
  await button('Browse guides').click();
  await page.locator('aside').getByText('Установка', { exact: true }).click();
  await page.waitForURL(host + base + '/docs/install-ru/');
  for (const url of [
    '/docs/api/',
    '/docs/sdk/',
    '/docs/install-ru/',
    '/api/server.result/',
    '/skills/',
    '/changes/'
  ]) {
    await open(url);
  }
  await page.addInitScript(() => {
    Object.defineProperty(window, 'localStorage', {
      get() {
        throw new Error('Storage disabled');
      }
    });
  });
  await open('/');
  assert.equal(await theme(), 'dark');
  await button('Switch to light theme').click();
  assert.equal(await theme(), 'light');
  assert.deepEqual(errors, []);
  console.log('Chrome desktop and mobile routes, relay, search, copy, API shapes and downloads OK');
} finally {
  await browser.close();
  await server?.close();
}
