// Synthetic values only. No example is executed in the visitor's browser.
import { execFileSync } from 'node:child_process';
import { methods } from './content.js';
const allocation = {
  plan: 'shared',
  units: 1,
  storage_gib: 0,
  egress_gib: 0,
  backup_gib: 0,
  ha: false
};
const values = {
  role: 'support',
  id: 7,
  decision: 'dismiss',
  message_id: 12,
  disabled: false,
  name: 'player_a',
  provider: 'studio',
  purpose: 'link',
  subject: 'user_42',
  target_id: 7,
  revision: 1,
  enabled: true,
  cap_cents: 1100,
  ...allocation,
  allocation,
  expected_cents: 550,
  generation: 1,
  seconds: 60,
  owner_id: 7,
  version: 0,
  data: { level: 1 },
  puts: [{ owner_id: 7, name: 'slot_1', version: 0, data: { level: 1 } }],
  names: ['slot_1'],
  ruleset: 'sparks',
  action: 'check_removal',
  match_id: 31,
  tournament_id: 7,
  slot: 5,
  server: 'arena-1',
  winner_id: 7,
  ticks: 100,
  simulation_ns: 500000,
  region: 'local',
  turn_seconds: 60,
  queue_id: 5,
  accept: true,
  take: 2,
  capacity: 2,
  lobby_id: 3,
  account_id: 8,
  party_id: 4,
  command: { points: 1 },
  player_id: 8,
  ready: true,
  group_id: 6,
  text: '🎮',
  after: 0
};
const dynamic = new Set(['proof', 'secret', 'request_id', 'period', 'server_token']);
function body(name, input) {
  const payload = {};
  for (const key of Object.keys(input)) {
    if (key.endsWith('?')) continue;
    if (dynamic.has(key)) payload[key] = Symbol(key);
    else if (key === 'action' && name === 'admin.assignment') payload[key] = 'inspect';
    else if (key === 'name' && name.startsWith('object.')) payload[key] = 'slot_1';
    else if (key === 'name' && name === 'admin.drain') payload[key] = 'node-a';
    else if (key === 'version' && name.endsWith('.delete')) payload[key] = 42;
    else if (Object.hasOwn(values, key)) payload[key] = values[key];
    else throw Error('Missing example for ' + name + ' / ' + key);
  }
  return payload;
}
function literal(value, lang, depth = 0) {
  if (typeof value === 'symbol') return value.description;
  if (Array.isArray(value))
    return (
      (lang === 'go' ? '[]any' : '') +
      (lang === 'lua' || lang === 'go' ? '{' : '[') +
      value.map((v) => literal(v, lang, depth + 1)).join(', ') +
      (lang === 'lua' || lang === 'go' ? '}' : ']')
    );
  if (typeof value !== 'object') return JSON.stringify(value);
  const entries = Object.entries(value).map(
    ([key, v]) =>
      (lang === 'lua' ? key + ' = ' : JSON.stringify(key) + ': ') + literal(v, lang, depth + 1)
  );
  const indent = '  '.repeat(depth);
  const inside =
    entries.join(', ').length > 32 || entries.length >= 3
      ? '\n' +
        indent +
        '  ' +
        entries.join(',\n' + indent + '  ') +
        (lang === 'go' ? ',' : '') +
        '\n' +
        indent
      : entries.join(', ');
  return (lang === 'go' ? 'Object' : '') + '{' + inside + '}';
}

const requests = Object.fromEntries(
  methods.map(({ name, schema: { input } }) => [name, { input, values: body(name, input) }])
);
const typed = JSON.parse(
  execFileSync('cargo', ['xtask', 'samples'], {
    cwd: '..',
    input: JSON.stringify(requests, (_, v) =>
      typeof v === 'symbol' ? { variable: v.description } : v
    ),
    encoding: 'utf8'
  })
);
export function calls({ name }) {
  const args = requests[name].values;
  const { client, role, go, rust } = typed[name];
  const method = name.replace('.', '_');
  const auth = { public: '', player: 'token', admin: 'admin_token', server: 'server_token' }[role];
  const token = auth ? ', ' + auth : '';
  const required = token || ', ""';
  const op = JSON.stringify(name) + ', ';
  return {
    auth,
    role,
    values: JSON.parse(JSON.stringify(args, (_, v) => (typeof v === 'symbol' ? v.description : v))),
    sdk: [
      'local result, err = ' + client + ':' + method + '(' + literal(args, 'lua') + ')',
      'const result = await ' + client + '.' + name + '(' + literal(args, 'ts') + ');',
      go,
      rust,
      'var result := await ' + client + '.rpc_' + method + '(' + literal(args, 'gdscript') + ')'
    ],
    variables: Object.keys(args).filter((key) => dynamic.has(key)),
    code: [
      'local result = rpc(' + op + literal(args, 'lua') + token + ')',
      'const result = await rpc(' + op + literal(args, 'ts') + token + ');',
      'result := rpc(' + op + literal(args, 'go') + required + ')\n_ = result',
      'let result = rpc(' + op + 'json!(' + literal(args, 'rust') + ')' + required + ')?;'
    ]
  };
}
