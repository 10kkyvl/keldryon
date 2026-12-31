import { article, guides, methods, describe } from '../../../../lib/server/content.js';
import { menu } from '../../../../lib/server/menu.js';
import { calls } from '../../../../lib/server/calls.js';
import { guide, operation } from '../../../../lib/paths.js';
import { error, redirect } from '@sveltejs/kit';
import { readFileSync } from 'node:fs';

export function load({ params }) {
  const ru = params.lang === 'ru';
  if (params.id === 'install-ru') redirect(308, guide('install', true));
  const list = guides(ru);
  const index = list.findIndex((g) => g.id === (params.id || ''));
  if (index < 0) error(404, ru ? 'Руководство не найдено' : 'Guide not found');
  const examples =
    params.id === 'clients'
      ? ['profile.lua', 'profile.mts', 'profile.go', 'rust/src/main.rs'].map((file) =>
          readFileSync('../examples/http/' + file, 'utf8').trimEnd()
        )
      : null;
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
        code: calls(methods.find((m) => m.name === name)).code,
        summary: describe(name, ru),
        url: operation(name, ru)
      }
    : null;
  return {
    sample,
    doc: article(list[index], ru),
    groups: menu(ru),
    prev: list[index - 1],
    next: list[index + 1],
    examples
  };
}
