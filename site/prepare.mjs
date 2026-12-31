import { readFileSync, writeFileSync, mkdirSync, rmSync, copyFileSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { guides, skills, methods, version } from './src/lib/server/content.js';
import { origin, base, repo } from './src/lib/paths.js';
import { landscape } from './valley.mjs';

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

for (const s of skills) {
  mkdirSync(`${out}/skills/${s.id}`, { recursive: true });
  write(s.file, s.raw);
}
execFileSync('python3', ['bundle.py', ...skills.map((s) => s.file)], { stdio: 'inherit' });
const home = origin + base;
const links = guides.map((g) => `- [${g.label}](${origin}${g.url})`);
const files = skills.map((s) => `- [${s.title}](${home}/${s.file})`);
const index = `# Keldryon v${version}

> Apache-2.0 Rust game backend for local development. Keep credentials private and use synthetic data on loopback.

- [Repository](${repo})
- [RPC reference, ${methods.length} operations](${home}/api/)
- [All guides](${home}/llms-full.txt)

## Guides

${links.join('\n')}

## Agent skills

${files.join('\n')}
`;
write('llms.txt', index);
write(
  'llms-full.txt',
  index +
    guides
      .map(
        (g) =>
          '\n\n' +
          read('../' + g.file).replace(
            /\]\(([^)\s]+)\)/g,
            (_, href) => '](' + new URL(href, repo + '/blob/main/' + g.file).href + ')'
          )
      )
      .join('')
);
write('robots.txt', `User-agent: *\nAllow: /\nSitemap: ${home}/sitemap.xml\n`);
const pages = [
  base + '/',
  base + '/api/',
  base + '/skills/',
  base + '/changes/',
  ...[...guides, ...methods].map((r) => r.url)
];
write(
  'sitemap.xml',
  '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">' +
    pages.map((path) => `<url><loc>${origin}${path}</loc></url>`).join('') +
    '</urlset>'
);
