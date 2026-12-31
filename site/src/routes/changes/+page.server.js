import { article } from '../../lib/server/content.js';
export function load() {
  return { doc: article({ section: 'Release notes', file: 'CHANGELOG.md' }) };
}
