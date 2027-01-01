// Exercise the production bundle under its project path, including direct deep links.
import { readFileSync } from 'node:fs';
import { chromium } from 'playwright-core';
import { preview } from 'vite';
import assert from 'node:assert/strict';
import { base, origin } from './src/lib/paths.js';
import { methods, room, skills, version } from './src/lib/server/content.js';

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
  const example = page.locator('.sample .snippet pre code').first();
  const choose = (name) => page.locator('.sample').first().getByRole('button', { name, exact: true }).click();
  const colours = (code) =>
    code.evaluate((el) =>
      [...new Set(Array.from(el.querySelectorAll('span'), (s) => getComputedStyle(s).color))].sort()
    );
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
  const command = page.locator('article pre code').first();
  const lightColours = await colours(command);
  assert(lightColours.length >= 2);
  await button('Switch to dark theme').click();
  const darkColours = await colours(command);
  assert(darkColours.length >= 2);
  assert.notDeepEqual(lightColours, darkColours);
  await open('/');
  assert.equal(await theme(), 'dark');
  await button('Watch “hello” travel').click();
  await button('Replay message').waitFor();
  assert.equal(await page.locator('.bubble').textContent(), 'hello');
  // Match both directions against the guest conversation, including peer delivery.
  const frames = room.filter((row) => row.send && typeof row.send === 'object');
  const steps = [
    ['Create', 1, { op: 'create' }],
    ['Join', 2, { op: 'join', room: 'R' }],
    ['Send', 1, { op: 'say', room: 'R', text: 'hello' }],
    ['Blocked', 3, { op: 'say', room: 'R', text: 'outside' }],
    ['Leave', 2, { op: 'leave' }]
  ];
  const trace = page.locator('.trace');
  for (const [label, client, send] of steps) {
    await button(label).focus();
    await page.keyboard.press('Enter');
    assert.equal(await button(label).getAttribute('aria-pressed'), 'true');
    const event = frames.find(
      (r) => r.client === client && JSON.stringify(r.send) === JSON.stringify(send)
    );
    assert(event);
    assert.deepEqual(
      (await trace.locator('code').allTextContents()).map((s) => JSON.parse(s)),
      [send, event.expect]
    );
    if (label === 'Send') {
      assert.deepEqual(room[room.indexOf(event) + 1], { client: 2, expect: event.expect });
      assert((await trace.innerText()).includes('Players 1 & 2'));
    }
    if (label === 'Blocked') assert.equal(event.expect.code, 'not_member');
  }
  await button('Arena').click();
  await button('Copy').click();
  assert((await copied()).includes('cargo xtask arena'));
  await page.getByText('Install Keldryon', { exact: true }).click();
  await page.locator('[data-copy]').first().click();
  assert((await copied()).includes('cargo run --locked -- demo'));
  await page.keyboard.press('Control+k');
  await page.getByLabel('Search query').fill('match.move');
  await page.locator('.hits a').first().getByText('match.move', { exact: true }).waitFor();
  await page.keyboard.press('Enter');
  await page.waitForURL(host + base + '/api/match.move/');
  assert.equal(await page.locator('h1').textContent(), 'match.move');
  assert((await page.locator('.rpc article p').first().innerText()).includes('sparks'));
  const shape = await page.locator('.schema pre').first().textContent();
  assert.deepEqual(JSON.parse(shape), methods.find((m) => m.name === 'match.move').schema.input);
  assert((await colours(page.locator('.schema pre code').first())).length >= 2);
  assert((await example.textContent()).includes('await player.match.move('));
  await choose('Lua');
  assert((await example.textContent()).includes('player:match_move('));
  await choose('HTTP');
  assert((await example.textContent()).startsWith('local result = rpc("match.move"'));
  await choose('SDK');
  await page.locator('.sample summary').click();
  assert((await page.locator('.sample details pre').textContent()).includes('k.player(port, token)'));
  await page.getByLabel('Filter operations').fill('auth.login');
  await page.locator('aside a').getByText('auth.login', { exact: true }).click();
  await page.waitForURL(host + base + '/api/auth.login/');
  await open('/skills/');
  const download = page.waitForEvent('download');
  await page.getByText('Download all', { exact: true }).click();
  assert.equal((await download).suggestedFilename(), 'skills.zip');
  await button('Copy request').first().click();
  assert((await copied()).startsWith('Use keldryon-start to run'));
  await button('Copy skill').first().click();
  assert.equal(await copied(), skills()[0].raw);
  async function packages(ru) {
    await open(ru ? '/ru/docs/packages/' : '/docs/packages/');
    const commands = await page.locator('article .snippet pre code').allTextContents();
    const url = 'https://github.com/10kkyvl/keldryon';
    const download = url + '/releases/download/v' + version + '/';
    assert(commands.includes('npm install ' + download + 'keldryon-sdk.tgz'));
    assert(commands.includes('go get github.com/10kkyvl/keldryon/sdk/go@v' + version));
    assert(commands.includes('cargo add keldryon-sdk --git ' + url + '.git --tag v' + version));
    assert(commands.includes('luarocks --lua-version=5.4 install ' + download +
      'keldryon-' + version.replace('-', '.') + '-1.src.rock'));
    const addon = JSON.parse(commands.find((s) => s.startsWith('{'))).addons.keldryon;
    assert.deepEqual(addon, { url: url + '.git', checkout: 'v' + version, subfolder: 'addons/keldryon' });
    assert(commands.includes('godotenv addons install'));
    assert(commands.includes('const Client = preload("res://addons/keldryon/operations.gd")'));
    assert(!(await page.locator('article').innerText()).includes('X.Y.Z'));
    await page.locator('article .snippet button[data-copy]').first().click();
    assert.equal(await copied(), commands[0]);
    const unity = (ru ? '/ru' : '') + '/docs/unity/';
    assert((await page.locator('article').innerText()).includes('keldryon-unity.tgz'));
    await page.locator('article a[href$="/docs/unity/"]').first().click();
    await page.waitForURL(host + base + unity);
    const guide = await page.locator('article').innerText();
    for (const text of ['dev.keldryon.client', 'keldryon-unity.tgz', 'Sparks v6 won',
        ru ? 'Установка пакета' : 'Install the package']) assert(guide.includes(text));
  }
  await packages(false);
  await page.setViewportSize({ width: 375, height: 810 });
  await open('/');
  await button('Blocked').click();
  assert((await trace.innerText()).includes('not_member'));
  assert(await trace.evaluate((el) => el.scrollWidth <= el.clientWidth));
  await button('Menu').click();
  await page.getByRole('navigation').getByText('Docs', { exact: true }).click();
  await button('Browse guides').click();
  await page.locator('aside').getByText('Installation', { exact: true }).click();
  await page.waitForURL(host + base + '/docs/install/');
  const lang = async (expected, path) => {
    await page.waitForURL(host + base + path);
    assert.equal(await page.locator('html').getAttribute('lang'), expected);
    assert.equal(
      await page.locator('link[rel="canonical"]').getAttribute('href'),
      origin + base + path.split('#')[0]
    );
  };
  await page.locator('.language').click();
  await lang('ru', '/ru/docs/install/');
  await button('Все руководства').click();
  await page.locator('aside').getByText('Первое сохранение', { exact: true }).click();
  await lang('ru', '/ru/docs/clients/');
  await page.locator('#example .sample button[aria-pressed="true"]').getByText('Lua').waitFor();
  const sample = page.locator('#example .sample .snippet').last();
  const languages = ['Lua', 'TypeScript', 'Go', 'Rust', 'Godot'];
  for (const [mode, name] of [
    ['SDK', 'profile'],
    ['WebSocket', 'guest']
  ]) {
    await choose(mode);
    const files = [
      'lua/examples/' + name + '.lua',
      'examples/' + name + '.mts',
      'go/examples/' + name + '/main.go',
      'rust/examples/' + name + '.rs',
      'examples/' + name + '.gd'
    ];
    for (const [i, label] of languages.entries()) {
      await choose(label);
      const text = readFileSync('../sdk/' + files[i], 'utf8').trimEnd();
      const source = sample.locator('code');
      assert.equal(await source.textContent(), text);
      assert((await colours(source)).length >= 3, 'Missing syntax highlighting ' + label);
      await sample.locator('button').click();
      assert.equal(await copied(), text);
      assert((await example.textContent()).includes(mode === 'SDK' ? '--sdk' : '--guest'));
      assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    }
  }
  await choose('HTTP');
  for (const [label, file] of [
    ['Lua', 'profile.lua'],
    ['TypeScript', 'profile.mts'],
    ['Go', 'profile.go'],
    ['Rust', 'rust/src/main.rs']
  ]) {
    await page.locator('#example .sample').getByRole('button', { name: label, exact: true }).click();
    const code = readFileSync('../examples/http/' + file, 'utf8').trimEnd();
    assert.equal(await sample.locator('code').textContent(), code);
    await sample.locator('button').click();
    assert.equal(await copied(), code);
  }
  await page.keyboard.press('Control+k');
  const field = page.getByLabel('Поисковый запрос');
  await field.fill('Установка');
  await page.locator('.hits a').first().getByText('Установка', { exact: true }).waitFor();
  assert(
    await page
      .locator('.hits a')
      .evaluateAll((links) => links.every((l) => l.pathname.includes('/ru/')))
  );
  await field.fill('match.move');
  await page.keyboard.press('Enter');
  await lang('ru', '/ru/api/match.move/');
  await page.locator('.sample button[aria-pressed="true"]').getByText('Rust').waitFor();
  assert((await example.innerText()).includes('player.match_move(&MatchMoveInput'));
  await choose('HTTP');
  assert((await example.innerText()).includes('json!'));
  await page.reload({ waitUntil: 'networkidle' });
  await lang('ru', '/ru/api/match.move/');
  await open('/');
  await lang('ru', '/ru/');
  await button('Отказ').click();
  assert((await trace.innerText()).includes('not_member'));
  await packages(true);
  await open('/ru/skills/');
  await button('Скопировать навык').first().click();
  assert.equal(await copied(), skills(true)[0].raw);
  await page.locator('.language').click();
  await lang('en', '/skills/');
  await open('/');
  await lang('en', '/');
  await open('/docs/install-ru/');
  await lang('ru', '/ru/docs/install/');
  for (const url of [
    '/docs/api/',
    '/docs/sdk/',
    '/ru/docs/api/',
    '/ru/docs/sdk/',
    '/ru/docs/clients/',
    '/ru/changes/',
    '/ru/api/server.result/',
    '/ru/docs/custom-rules/',
    '/docs/team-game/',
    '/ru/api/team.join/',
    '/api/team.move/',
    '/api/server.result/',
    '/skills/',
    '/changes/'
  ]) {
    await open(url);
  }
  for (const lang of ['', '/ru']) {
    await open(lang + '/docs/protocol/#exercise');
    const exercise = page.locator('#exercise');
    assert.equal(await exercise.locator('h2').innerText(), lang ? 'Возврат в комнату' : 'Rejoin a room');
    for (const [label, file] of [
      ['Lua', 'lua/examples/resume.lua'],
      ['Go', 'go/examples/resume/main.go'],
      ['Rust', 'rust/examples/resume.rs'],
      ['TypeScript', 'examples/resume.mts'],
      ['Godot', 'examples/resume.gd']
    ]) {
      await exercise.getByRole('button', { name: label, exact: true }).click();
      assert((await exercise.innerText()).includes(lang ? 'Без базы данных' : 'No database'));
      const code = exercise.locator('pre code');
      assert((await code.first().textContent()).includes('--resume'));
      assert.equal(await code.last().textContent(), readFileSync('../sdk/' + file, 'utf8').trimEnd());
    }
  }
  for (const lang of ['', '/ru']) {
    for (const [route, mode, runner] of [
      ['arena', 'arena', 'cargo xtask arena-clients'],
      ['gateway', 'edge', 'cargo xtask edge --engine godot --only'],
      ['clients', 'session', 'cargo xtask player-session']
    ]) {
      await open(lang + '/docs/' + route + '/#exercise');
      const exercise = page.locator('#exercise');
      for (const [label, id, file] of [
        ['Lua', 'lua', 'lua/examples/' + mode + '.lua'],
        ['Go', 'go', 'go/examples/' + mode + '/main.go'],
        ['Rust', 'rust', 'rust/examples/' + mode + '.rs'],
        ['TypeScript', 'ts', 'examples/' + mode + '.mts'],
        ['Godot', 'godot', 'examples/' + mode + '.gd']
      ]) {
        await exercise.getByRole('button', { name: label, exact: true }).click();
        const code = exercise.locator('pre code');
        assert((await code.first().textContent()).includes(runner + ' ' + id));
        assert.equal(await code.last().textContent(), readFileSync('../sdk/' + file, 'utf8').trimEnd());
        assert((await exercise.innerText()).includes(lang ? 'Тестовая база' : 'Disposable database'));
      }
    }
  }
  for (const [route, name] of [
    ['auth', 'rotation'],
    ['data', 'replay']
  ]) {
    await open('/ru/docs/' + route + '/#exercise');
    await page.locator('#exercise').getByRole('button', { name: 'Godot', exact: true }).click();
    const saved = readFileSync('../sdk/examples/' + name + '.gd', 'utf8').trimEnd();
    assert.equal(await page.locator('#exercise pre code').last().textContent(), saved);
    assert.equal(await page.locator('#example .shelltabs [aria-pressed="true"]').innerText(), 'Godot');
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
  await page.locator('.language').click();
  await lang('ru', '/ru/');
  await button('Меню').click();
  await page.locator('nav').getByText('Примеры', { exact: true }).click();
  await lang('ru', '/ru/docs/clients/#example');
  await page.locator('#example .sample').getByRole('button', { name: 'Go', exact: true }).click();
  assert((await sample.innerText()).includes('package main'));
  assert.deepEqual(errors, []);
  console.log(
    'Chrome EN/RU, Unity install guide, five SDK examples, four HTTP clients, highlighted source and clipboard parity, desktop and mobile routes, animation, room example, search, copy, API and downloads OK'
  );
} finally {
  await browser.close();
  await server?.close();
}
