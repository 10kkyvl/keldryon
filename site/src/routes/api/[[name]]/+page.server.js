import { methods } from '../../../lib/server/content.js';
import { error } from '@sveltejs/kit';
export function load({ params }) {
  const selected = methods.find((m) => m.name === (params.name || 'auth.register'));
  if (!selected) error(404, 'Unknown operation');
  return { selected, methods: methods.map(({ name, module, url }) => ({ name, module, url })) };
}
