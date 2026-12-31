// Run via tools/alpha.py sdk on a new database. Keep the old imports pinned.
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { playerClient, publicClient, RpcError } from "../fixtures/compat/v1/index.ts";

const port = Number(process.argv[2]);
async function register() {
  const { id, token } = await publicClient(port).call("auth.register", {
    name: "old_" + randomBytes(8).toString("hex"),
  });
  return { id, client: playerClient(port, token) };
}

try {
  const first = await register();
  const second = await register();
  const [a, b] = [first.client, second.client];
  const queue = { region: "legacy", turn_seconds: 60 };
  assert.equal((await a.call("queue.join", queue)).state, "queued");
  const ready = await b.call("queue.join", queue);
  assert.equal(ready.state, "ready");
  assert.deepEqual(await a.call("match.current", {}), ready);
  const key = { match_id: ready.match_id };
  for (const player of [a, b]) {
    await player.call("match.ready", { ...key, accept: true });
  }
  let move;
  for (const [version, take] of [3, 2, 3, 2, 1, 1].entries()) {
    move = { ...key, version, take };
    const snapshot = await (version % 2 ? b : a).call("match.move", move);
    assert.deepEqual(await (version % 2 ? a : b).call("match.get", key), snapshot);
  }
  assert.equal((await a.call("match.get", key)).winner_id, second.id);
  await assert.rejects(b.call("match.move", move), error =>
    error instanceof RpcError && error.status === 409 && error.code === "conflict");
  assert.equal((await a.call("wallet.get", {})).coins, 0);
  assert.equal((await b.call("wallet.get", {})).coins, 10);
  const { items } = await b.call("wallet.history", {});
  assert.equal(items.length, 1);
  assert.equal(items[0].match_id, key.match_id);
  for (const player of [a, b]) await player.call("auth.logout", {});
  console.log("Installed SDK queue, match, stale move and one award OK");
} catch (error) {
  console.error(error instanceof RpcError ? error.message : "Installed SDK assertion failed");
  process.exitCode = 1;
}
