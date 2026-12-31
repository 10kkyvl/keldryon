import { playerClient, publicClient } from "../index.ts";
import assert from "node:assert/strict";
import { env } from "node:process";

const port = Number(env.PORT);
const account = await publicClient(port).auth.register({ name: "example_replay_ts" });
const player = playerClient(port, account.token);
const key = { owner_id: account.id, name: "slot" };
const request = {
  request_id: crypto.randomUUID().replaceAll("-", ""),
  puts: [{ ...key, version: 0, data: { level: 1 } }],
};

try {
  const first = await player.object.batch(request);
  const replay = await player.object.batch(request);
  const slot = await player.object.get(key);
  assert.deepEqual(first, replay);
  assert.deepEqual(first, { request_id: request.request_id, versions: [slot.version] });
  assert.deepEqual(slot.data, { level: 1 });
} finally {
  assert((await player.auth.logout({})).revoked);
}
console.log("replay=ok");
