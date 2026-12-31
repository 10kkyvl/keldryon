// Shiki runs once per build process. Only escaped, highlighted text reaches the browser.
import { createHighlighter } from 'shiki';
import { globSync, readFileSync } from 'node:fs';

const langs = new Set(['lua', 'ts', 'go', 'rust', 'gdscript', 'json', 'sh', 'markdown']);
for (const path of globSync(['../docs/**/*.md', '../CHANGELOG.md'])) {
  for (const [, tag] of readFileSync(path, 'utf8').matchAll(/^```([\w+-]+)/gm)) {
    if (tag !== 'text') langs.add(tag);
  }
}
const themes = { dark: 'github-dark', light: 'github-light' };
const highlighter = await createHighlighter({ langs: [...langs], themes: Object.values(themes) });
const cache = new Map();

export function highlight(source, lang) {
  const key = lang + '\0' + source;
  if (!cache.has(key)) {
    const html = highlighter.codeToHtml(source, {
      lang: lang || 'text',
      themes,
      defaultColor: false,
      structure: 'inline'
    });
    // A real LF keeps textContent identical to the copied program and its indentation.
    cache.set(key, html.replaceAll('<br>', '\n'));
  }
  return cache.get(key);
}
