import { readdirSync, readFileSync } from 'node:fs';
import { posix, resolve } from 'node:path';
import MarkdownIt from 'markdown-it';
import GithubSlugger from 'github-slugger';
import { base, repo, guide, operation } from '../paths.js';

const root = resolve('..');
const read = (path) => readFileSync(resolve(root, path), 'utf8');
const list = (path) => readdirSync(resolve(root, path)).sort();
export const version = read('Cargo.toml').match(/^version = "([^"]+)"/m)[1];
export const room = JSON.parse(read('fixtures/v1/room.json'));
export const groups = [
  [
    'Start here',
    { '': 'Overview', install: 'Installation', 'install-ru': 'Установка', skills: 'AI setup' }
  ],
  [
    'Connect clients',
    {
      protocol: 'WebSocket rooms',
      sdk: 'TypeScript',
      godot: 'Godot',
      compatibility: 'Client compatibility'
    }
  ],
  [
    'Build a game',
    {
      api: 'Persistent API',
      auth: 'Authentication',
      data: 'Profiles & saves',
      game: 'Matchmaking',
      lobby: 'Private lobbies',
      party: 'Parties',
      social: 'Friends & groups',
      notifications: 'Notifications',
      economy: 'Rewards & standings'
    }
  ],
  [
    'Run servers',
    {
      arena: 'Real-time race',
      dispatch: 'Dedicated servers',
      cluster: 'Regional workers',
      console: 'Developer console',
      budget: 'Spending limits',
      projects: 'Project isolation'
    }
  ],
  [
    'Operate & recover',
    {
      operations: 'Docker & backups',
      failover: 'Failover',
      recovery: 'Restore a game',
      releases: 'Offline updates',
      byos: 'Studio-owned hosts',
      upgrade: 'Upgrade & rollback'
    }
  ],
  [
    'Under the hood',
    { architecture: 'Architecture', benchmarks: 'Relay benchmarks', multiload: 'Two-server latency' }
  ]
];
export const guides = groups.flatMap(([section, items]) =>
  Object.entries(items).map(([id, label]) => ({
    id,
    label,
    section,
    file: `docs/${id || 'README'}.md`,
    url: guide(id)
  }))
);
if (list('docs').filter((f) => f.endsWith('.md')).length !== guides.length)
  throw Error('Reconcile guide navigation with docs/*.md');

const skillGuide = read('docs/skills.md');
export const skills = list('skills')
  .map((id) => {
    if (!/^keldryon-[a-z-]+$/.test(id)) throw Error('Unexpected skill directory');
    const file = `skills/${id}/SKILL.md`;
    const raw = read(file);
    const match = raw.match(
      /^---\nname: ([a-z-]+)\ndescription: ([^:\n]+)\nlicense: Apache-2\.0\n---\n\n# (.+)\n/
    );
    if (!match || match[1] !== id) throw Error('Invalid public skill ' + id);
    return { id, file, raw, title: match[3], description: match[2], url: `${base}/skills/#${id}` };
  })
  .sort((a, b) => skillGuide.indexOf(a.file) - skillGuide.indexOf(b.file));

export const methods = list('api')
  .filter((f) => f.endsWith('.json'))
  .flatMap((f) =>
    Object.entries(JSON.parse(read('api/' + f))).map(([name, schema]) => ({
      name,
      module: f.slice(0, -5),
      url: operation(name),
      schema
    }))
  );
if (new Set(methods.map((m) => m.name)).size !== methods.length) throw Error('Duplicate RPC');

function link(from, href) {
  if (href.startsWith('https://') || href.startsWith('#')) return href;
  const [path, anchor] = href.split('#');
  const target = posix.normalize(posix.join(posix.dirname(from), path));
  const local = guides.find((g) => g.file === target) || skills.find((s) => s.file === target);
  const url =
    local?.url || (target === 'CHANGELOG.md' ? base + '/changes/' : repo + '/blob/main/' + target);
  return url + (anchor ? '#' + anchor : '');
}

const md = new MarkdownIt({ html: false });
md.renderer.rules.table_open = () => '<div class="scroll-table"><table>';
md.renderer.rules.table_close = () => '</table></div>';
md.renderer.rules.fence = (tokens, i) => {
  const { info, content } = tokens[i];
  return `<div class="snippet"><div class="code-bar"><span>${md.utils.escapeHtml(info || 'text')}</span><button type="button" data-copy>Copy</button></div><pre><code>${md.utils.escapeHtml(content.trimEnd())}</code></pre></div>`;
};
export function article(record) {
  const raw = read(record.file);
  const toc = [];
  const slugger = new GithubSlugger();
  const tokens = md.parse(raw, {});
  const title = tokens[1].content;
  if (tokens[0].tag !== 'h1') throw Error('Missing title in ' + record.file);
  for (const [i, token] of tokens.entries()) {
    for (const child of token.children || []) {
      if (child.type === 'link_open') child.attrSet('href', link(record.file, child.attrGet('href')));
    }
    if (token.type !== 'heading_open') continue;
    const text = tokens[i + 1].children.map((c) => c.content).join('');
    const id = slugger.slug(text);
    token.attrSet('id', id);
    if (token.tag === 'h2') toc.push({ text, id });
  }
  return { ...record, title, toc, html: md.renderer.render(tokens, md.options, {}) };
}

export function searchIndex() {
  return [
    ...guides.flatMap((g) =>
      read(g.file)
        .split(/^## /m)
        .map((part, i) => {
          const [title, ...body] = part.split('\n');
          const fragment = i ? '#' + article(g).toc[i - 1].id : '';
          return {
            title: i ? title : g.label,
            type: i ? g.label : g.section,
            url: g.url + fragment,
            body: body.join(' ').slice(0, 4000)
          };
        })
    ),
    ...methods.map((m) => ({ title: m.name, type: 'RPC', url: m.url, body: m.module })),
    ...skills.map((s) => ({ title: s.title, type: 'AI skill', url: s.url, body: s.description }))
  ];
}
