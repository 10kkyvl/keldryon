import { article } from '../../../lib/server/content.js';
export function load({ params }) {
  const ru = params.lang === 'ru';
  return {
    doc: article(
      {
        section: ru ? 'История версий' : 'Release notes',
        file: ru ? 'docs/ru/changes.md' : 'CHANGELOG.md'
      },
      ru
    )
  };
}
