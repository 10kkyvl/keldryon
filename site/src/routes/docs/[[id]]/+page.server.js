import { article, groups, guides } from '../../../lib/server/content.js';
import { error } from '@sveltejs/kit';

export function load({ params }) {
  const index = guides.findIndex((g) => g.id === (params.id || ''));
  if (index < 0) error(404, 'Guide not found');
  return { doc: article(guides[index]), groups, prev: guides[index - 1], next: guides[index + 1] };
}
