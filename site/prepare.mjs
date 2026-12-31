import { readFileSync, writeFileSync, mkdirSync, rmSync, copyFileSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { guides, skills, methods, version, link, releaseText } from './src/lib/server/content.js';
import { origin, base, repo, root } from './src/lib/paths.js';
import { landscape } from './valley.mjs';

execFileSync('python3', ['-B', '../sdk/generate.py', '--check'], { stdio: 'inherit' });
const out = 'generated';
rmSync(out, { recursive: true, force: true });
mkdirSync(out);
const read = (f) => readFileSync(f, 'utf8');
const write = (file, body) => writeFileSync(out + '/' + file, body);
copyFileSync('static/mark.svg', out + '/mark.svg');
write('valley.png', landscape());
write('valley-night.png', landscape(true));
const face = 'space-grotesk';
copyFileSync(
  `node_modules/@fontsource-variable/${face}/files/${face}-latin-wght-normal.woff2`,
  out + '/display.woff2'
);
const bundles = [
  'shiki',
  'svelte',
  '@sveltejs/kit',
  '@lucide/svelte',
  '@fontsource-variable/manrope',
  '@fontsource-variable/space-grotesk',
  'devalue',
  'esm-env'
];
write(
  'notices.txt',
  read('../LICENSE') +
    bundles
      .map((id) => {
        const dir = 'node_modules/' + id;
        const pkg = JSON.parse(read(dir + '/package.json'));
        const license = ['LICENSE', 'LICENSE.md', 'LICENSE.txt'].find((f) => {
          try {
            return read(dir + '/' + f);
          } catch {
            return false;
          }
        });
        if (!license) throw Error('Check license for ' + id);
        return `\n\n${id} ${pkg.version}\n${read(dir + '/' + license)}`;
      })
      .join('')
);

const pages = [];
for (const ru of [false, true]) {
  const prefix = ru ? 'ru/' : '';
  const home = origin + root(ru);
  const entries = guides(ru);
  const downloads = skills(ru);
  for (const s of downloads) {
    mkdirSync(out + '/' + prefix + 'skills/' + s.id, { recursive: true });
    write(prefix + s.file, s.raw);
  }
  execFileSync('python3', ['bundle.py', ru ? 'ru' : 'en', ...downloads.map((s) => s.file)], {
    stdio: 'inherit'
  });
  const lines = [
    '# Keldryon v' + version,
    ru
      ? '> Локальный игровой сервер на Rust под лицензией Apache-2.0. Используйте вымышленные данные и не публикуйте ключи.'
      : '> Apache-2.0 Rust game backend for local development. Keep credentials private and use synthetic data on loopback.',
    '- [' +
      (ru ? 'Репозиторий' : 'Repository') +
      '](' +
      repo +
      ')\n- [' +
      (ru ? 'Справочник RPC' : 'RPC reference') +
      ' (' +
      methods.length +
      ')](' +
      home +
      '/api/)\n- [' +
      (ru ? 'Все руководства' : 'All guides') +
      '](' +
      home +
      '/llms-full.txt)',
    ru ? '## Руководства' : '## Guides',
    entries.map((g) => '- [' + g.label + '](' + origin + g.url + ')').join('\n'),
    ru ? '## Навыки ИИ' : '## Agent skills',
    downloads.map((s) => '- [' + s.title + '](' + home + '/' + s.file + ')').join('\n')
  ];
  write(prefix + 'llms.txt', lines.join('\n\n') + '\n');
  for (const g of entries) {
    lines.push(
      releaseText(g.file).replace(
        /\]\(([^)\s]+)\)/g,
        (_, href) => '](' + new URL(link(g.file, href, ru), origin + g.url).href + ')'
      )
    );
  }
  write(prefix + 'llms-full.txt', lines.join('\n\n') + '\n');
  pages.push(
    ...['/', '/api/', '/skills/', '/changes/'].map((p) => root(ru) + p),
    ...entries.map((g) => g.url),
    ...methods.map((m) => root(ru) + '/api/' + m.name + '/')
  );
}
const home = origin + base;
write('robots.txt', `User-agent: *\nAllow: /\nSitemap: ${home}/sitemap.xml\n`);
write(
  'sitemap.xml',
  '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">' +
    pages.map((path) => `<url><loc>${origin}${path}</loc></url>`).join('') +
    '</urlset>'
);
