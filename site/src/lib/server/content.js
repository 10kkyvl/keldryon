import { readdirSync, readFileSync } from 'node:fs';
import { posix, resolve } from 'node:path';
import { highlight } from './highlight.js';
import MarkdownIt from 'markdown-it';
import { menu } from './menu.js';
import { descriptions } from './descriptions.js';
import GithubSlugger from 'github-slugger';
import { root as prefix, repo, guide, operation } from '../paths.js';

const root = resolve('..');
const read = (path) => readFileSync(resolve(root, path), 'utf8');
const list = (path) => readdirSync(resolve(root, path)).sort();
export const version = read('Cargo.toml').match(/^version = "([^"]+)"/m)[1];
// The Markdown in Git remains a template. All downloads and search use this build's version.
export function releaseText(path) {
  const source = read(path);
  if (path.endsWith('packages.md')) {
    return source
      .replace(/ (?:In the source Markdown|Если читаете исходный Markdown).*$/gm, '')
      .replaceAll('vX.Y.Z', 'v' + version)
      .replaceAll('X.Y.Z-1.src.rock', version.replace('-', '.') + '-1.src.rock');
  }
  return source.replaceAll('vX.Y.Z', 'v' + version);
}
export const room = JSON.parse(read('fixtures/v1/room.json'));
export const guides = (ru = false) =>
  menu(ru).flatMap(([section, items]) =>
    Object.entries(items).map(([id, label]) => ({
      id,
      label,
      section,
      file:
        ru && id === 'install' ? 'docs/install-ru.md' : `docs/${ru ? 'ru/' : ''}${id || 'README'}.md`,
      url: guide(id, ru)
    }))
  );
for (const dir of ['docs', 'docs/ru']) {
  const known = [...guides(), ...guides(true), { file: 'docs/ru/changes.md' }].map((g) => g.file);
  for (const name of list(dir))
    if (name.endsWith('.md') && !known.includes(dir + '/' + name))
      throw Error('Missing navigation: ' + dir + '/' + name);
}

const skillGuide = read('docs/skills.md');
export const skills = (ru = false) =>
  list('skills')
    .map((id) => {
      if (!/^keldryon-[a-z-]+$/.test(id)) throw Error('Unexpected skill directory');
      const file = `skills/${id}/SKILL.md`;
      const source = ru ? file.replace('SKILL.md', 'SKILL.ru.md') : file;
      const raw = releaseText(source);
      const match = raw.match(
        /^---\nname: ([a-z-]+)\ndescription: ([^:\n]+)\nlicense: Apache-2\.0\n---\n\n# (.+)\n/
      );
      if (!match || match[1] !== id) throw Error('Invalid public skill ' + id);
      return {
        id,
        file,
        source,
        raw,
        title: match[3],
        description: match[2],
        url: `${prefix(ru)}/skills/#${id}`
      };
    })
    .sort((a, b) => skillGuide.indexOf(a.file) - skillGuide.indexOf(b.file));

export function describe(name, ru) {
  const text = descriptions[name]?.[ru ? 1 : 0];
  if (!text) throw Error('Missing operation description: ' + name);
  return text;
}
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

const targets = new Map();
export function link(from, href, ru = false) {
  if (href.startsWith('https://') || href.startsWith('#')) return href;
  const [path, anchor] = href.split('#');
  const target = posix.normalize(posix.join(posix.dirname(from), path));
  if (!targets.has(ru))
    targets.set(
      ru,
      new Map([...guides(ru), ...skills(ru)].map((item) => [item.source || item.file, item]))
    );
  const local = targets.get(ru).get(target);
  const url =
    local?.url ||
    (['CHANGELOG.md', 'docs/ru/changes.md'].includes(target)
      ? prefix(ru) + '/changes/'
      : repo + '/blob/main/' + target);
  return url + (anchor ? '#' + anchor : '');
}

const md = new MarkdownIt({ html: false });
md.renderer.rules.table_open = () => '<div class="scroll-table"><table>';
md.renderer.rules.table_close = () => '</table></div>';
md.renderer.rules.fence = (tokens, i, opts, env) => {
  const { info, content } = tokens[i];
  return `<div class="snippet"><div class="code-bar"><span>${md.utils.escapeHtml(info === 'sh' ? (env.ru ? 'Терминал' : 'Terminal') : info === 'text' ? (env.ru ? 'Текст' : 'Text') : info || '')}</span><button type="button" data-copy>${env.ru ? 'Копировать' : 'Copy'}</button></div><pre><code class="syntax">${highlight(content.trimEnd(), info)}</code></pre></div>`;
};
export function article(record, ru = false) {
  const raw = releaseText(record.file);
  const toc = [];
  const slugger = new GithubSlugger();
  const tokens = md.parse(raw, {});
  const title = tokens[1].content;
  if (tokens[0].tag !== 'h1') throw Error('Missing title in ' + record.file);
  for (const [i, token] of tokens.entries()) {
    for (const child of token.children || []) {
      if (child.type === 'link_open')
        child.attrSet('href', link(record.file, child.attrGet('href'), ru));
    }
    if (token.type !== 'heading_open') continue;
    const text = tokens[i + 1].children.map((c) => c.content).join('');
    const id = slugger.slug(text);
    token.attrSet('id', id);
    if (token.tag === 'h2') toc.push({ text, id });
  }
  const render = (part) => md.renderer.render(part, md.options, { ru });
  // The runnable program follows prerequisites, before troubleshooting.
  if (record.id === 'clients') {
    const pos = tokens.findIndex((t) => t.attrGet('id') === toc[1].id);
    toc.splice(1, 0, { id: 'example', text: ru ? 'Примеры с запуском' : 'Runnable examples' });
    return {
      ...record,
      title,
      toc,
      html: render(tokens.slice(0, pos)),
      after: render(tokens.slice(pos))
    };
  }
  return { ...record, title, toc, html: render(tokens) };
}

export function searchIndex(ru = false) {
  return [
    ...guides(ru).flatMap((g) =>
      releaseText(g.file)
        .split(/^## /m)
        .map((part, i) => {
          const [title, ...body] = part.split('\n');
          const fragment = i
            ? '#' + article(g, ru).toc.filter((t) => t.id !== 'example')[i - 1].id
            : '';
          return {
            title: i ? title : g.label,
            type: i ? g.label : g.section,
            url: g.url + fragment,
            body: body.join(' ').slice(0, 4000)
          };
        })
    ),
    ...methods.map((m) => ({
      title: m.name,
      type: 'RPC',
      url: operation(m.name, ru),
      body: describe(m.name, ru)
    })),
    ...skills(ru).map((s) => ({
      title: s.title,
      type: ru ? 'Навык ИИ' : 'AI skill',
      url: s.url,
      body: s.description
    }))
  ];
}
