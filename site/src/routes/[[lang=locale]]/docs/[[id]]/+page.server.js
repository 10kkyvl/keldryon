import { article, guides, methods, describe } from '../../../../lib/server/content.js';
import { menu } from '../../../../lib/server/menu.js';
import { operationExamples, programs } from '../../../../lib/server/examples.js';
import { guide, operation } from '../../../../lib/paths.js';
import { error, redirect } from '@sveltejs/kit';

export function load({ params }) {
  const ru = params.lang === 'ru';
  if (params.id === 'install-ru') redirect(308, guide('install', true));
  const list = guides(ru);
  const index = list.findIndex((g) => g.id === (params.id || ''));
  if (index < 0) error(404, ru ? 'Руководство не найдено' : 'Guide not found');
  const examples = params.id === 'clients' ? programs() : null;
  const name = {
    api: 'auth.register',
    auth: 'auth.me',
    game: 'match.move',
    lobby: 'lobby.create',
    social: 'chat.send',
    party: 'party.confirm',
    data: 'profile.put',
    economy: 'wallet.history',
    notifications: 'notification.wait',
    dispatch: 'arena.ticket'
  }[params.id];
  const sample = name
    ? {
        name,
        code: operationExamples(methods.find((m) => m.name === name)).code,
        summary: describe(name, ru),
        url: operation(name, ru)
      }
    : null;
  const exercise = params.id === 'auth' ? 'rotation' : params.id === 'data' ? 'replay' : null;
  return {
    exercise: exercise ? { name: exercise, code: programs(exercise) } : null,
    sample,
    doc: article(list[index], ru),
    groups: menu(ru),
    prev: list[index - 1],
    next: list[index + 1],
    examples
  };
}
