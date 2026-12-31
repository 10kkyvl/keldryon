import { version } from '../lib/server/content.js';
export function load({ params }) {
  return { version, ru: params.lang === 'ru' };
}
