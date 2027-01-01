import { methods, guides, describe } from '../../../../lib/server/content.js';
import { operationExamples } from '../../../../lib/server/examples.js';
import { highlight } from '../../../../lib/server/highlight.js';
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
    example: operationExamples(selected),
    shapes: Object.entries(selected.schema).map(([key, shape]) => {
      const text = JSON.stringify(shape, null, 2);
      return { key, text, html: highlight(text, 'json') };
    }),
    methods: methods.map(({ name, module }) => {
      const id = {
        admin: 'console',
        stream: 'notifications',
        team: 'team-game',
        season: 'economy',
        spectator: 'game',
        tournament: 'game'
      }[module] || module;
      return { name, module: labels[id], url: operation(name, ru), id };
    })
  };
}
