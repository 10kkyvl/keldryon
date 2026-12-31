import { highlight } from '../../../lib/server/highlight.js';
import { skills } from '../../../lib/server/content.js';
export function load({ params }) {
  return {
    skills: skills(params.lang === 'ru').map((s) => ({ ...s, html: highlight(s.raw, 'markdown') }))
  };
}
