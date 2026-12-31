// Synthetic inputs for the reference. Only the four complete programs create test data.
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
  player_id: 8,
  ready: true,
  group_id: 6,
  text: '🎮',
  after: 0
};
const dynamic = new Set(['proof', 'secret', 'request_id', 'period']);
function body(name, input) {
  const payload = {};
  for (const key of Object.keys(input)) {
    if (key.endsWith('?')) continue;
    if (dynamic.has(key)) payload[key] = Symbol(key);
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
    entries.join(', ').length > 43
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

export function calls({ name, schema }) {
  const args = body(name, schema.input);
  const auth = ['auth.register', 'auth.login', 'auth.login_external'].includes(name)
    ? ''
    : name.startsWith('admin.')
      ? 'admin_token'
      : name.startsWith('server.')
        ? 'server_token'
        : 'token';
  const token = auth ? ', ' + auth : '';
  const required = token || ', ""';
  const op = JSON.stringify(name) + ', ';
  return {
    auth,
    variables: Object.keys(args).filter((key) => dynamic.has(key)),
    code: [
      'local result = rpc(' + op + literal(args, 'lua') + token + ')',
      'const result = await rpc(' + op + literal(args, 'ts') + token + ');',
      'result := rpc(' + op + literal(args, 'go') + required + ')\n_ = result',
      'let result = rpc(' + op + 'json!(' + literal(args, 'rust') + ')' + required + ')?;'
    ]
  };
}
