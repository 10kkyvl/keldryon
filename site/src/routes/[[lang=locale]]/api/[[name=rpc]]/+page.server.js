import { methods, guides, describe } from '../../../../lib/server/content.js';
import { calls } from '../../../../lib/server/calls.js';
import { operation } from '../../../../lib/paths.js';
import { error } from '@sveltejs/kit';
export function load({ params }) {
  const ru = params.lang === 'ru';
  const selected = methods.find((m) => m.name === (params.name || 'auth.register'));
  if (!selected) error(404, ru ? 'Операция не найдена' : 'Unknown operation');
  const labels = Object.fromEntries(guides(ru).map((g) => [g.id, g.label]));
  return {
    selected,
    summary: describe(selected.name, ru),
    example: calls(selected),
    methods: methods.map(({ name, module }) => {
      const id = { admin: 'console', stream: 'notifications' }[module] || module;
      return { name, module: labels[id], url: operation(name, ru), id };
    })
  };
}
