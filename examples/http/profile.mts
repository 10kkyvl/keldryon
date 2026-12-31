import { env } from 'node:process';

const port = Number(env.PORT ?? 7350);
if (!Number.isInteger(port) || port < 1 || port > 65535) throw Error('PORT');

async function rpc(op: string, body: object, token?: string) {
  const headers = new Headers({ 'Content-Type': 'application/json' });
  if (token) headers.set('Authorization', 'Bearer ' + token);
  const response = await fetch(`http://127.0.0.1:${port}/v1/rpc/${op}`, {
    method: 'POST',
    headers,
    body: JSON.stringify(body),
    redirect: 'error',
    signal: AbortSignal.timeout(10_000)
  });
  if (response.status !== 200) throw Error(String(response.status));
  return response.json();
}

const player = await rpc('auth.register', { name: 'example_ts' });
const token = player.token;
const save = { owner_id: player.id, version: 0, data: { level: 1 } };
await rpc('profile.put', save, token);
const profile = await rpc('profile.get', { owner_id: player.id }, token);
await rpc('auth.logout', {}, token);
console.log('level=' + profile.data.level);
