import { skills } from '../../../lib/server/content.js';
export function load({ params }) {
  return { skills: skills(params.lang === 'ru') };
}
