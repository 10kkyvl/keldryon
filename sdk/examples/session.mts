// tools/player_session.py stands in for the game's account UI on a private pipe.
import assert from "node:assert/strict";
import { env, stdin } from "node:process";
import { createInterface } from "node:readline";
import { playerClient, publicClient, RpcError } from "../index.ts";

const port = Number(env.PORT);
const access = publicClient(port);
const input = createInterface({ input: stdin });
const lines = input[Symbol.asyncIterator]();

async function next() {
  const line = await lines.next();
  if (line.done) throw new Error("Game closed");
  return line.value;
}

async function confirmedLogin(name: string) {
  const action = await next();
  if (!action.startsWith("resume ")) throw new Error("Login cancelled");
  return access.auth.login({ name, secret: action.slice(7) });
}

const denied = (error: unknown) =>
  error instanceof RpcError && error.status === 401 && error.code === "unauthorized";

async function play() {
  console.log("ready");
  const match_id = Number(await next());
  let player = playerClient(port, await next());
  const { id, name } = await player.auth.me({});
  const key = { owner_id: id };
  const { version } = await player.profile.put({ ...key, version: 0, data: { level: 1 } });
  assert.equal((await player.match.move({ match_id, version: 4, take: 3 })).winner_id, id);
  console.log("saved");

  for (const [eventCount, operation] of ["save", "wait"].entries()) {
    if (await next() !== operation) throw new Error("Unexpected action");
    if (operation === "save") {
      await assert.rejects(player.profile.put({ ...key, version, data: { level: 2 } }), denied);
    } else {
      await assert.rejects(player.notification.wait({ after: 0 }), denied);
    }
    console.log("signed-out");
    const login = await confirmedLogin(name);
    assert.equal(login.id, id);
    player = playerClient(port, login.token);
    assert.equal((await player.auth.me({})).id, id);
    // Read a fresh view. No replay of the save or winning move.
    assert.deepEqual(await player.profile.get(key), { ...key, version, data: { level: 1 } });
    const match = await player.match.get({ match_id });
    assert(match.winner_id === id && match.version === 5);
    assert.equal((await player.wallet.get({})).coins, 10);
    assert.equal((await player.notification.list({})).notifications.length, eventCount);
    console.log("restored");
  }

  if (await next() !== "read") throw new Error("Unexpected action");
  await assert.rejects(player.auth.me({}), denied);
  console.log("signed-out");
  await assert.rejects(confirmedLogin(name), denied);
  console.log("denied");
  return id;
}

async function switchAccount(previous: number) {
  const player = playerClient(port, await next());
  const { id } = await player.auth.me({});
  assert.notEqual(id, previous);
  await assert.rejects(player.profile.get({ owner_id: previous }),
    error => error instanceof RpcError && error.status === 403 && error.code === "forbidden");
  assert.equal((await player.wallet.get({})).coins, 0);
  assert.deepEqual((await player.notification.list({})).notifications, []);
  assert((await player.auth.logout({})).revoked);
  await assert.rejects(player.auth.me({}), denied);
}

try {
  await switchAccount(await play());
  console.log("session=ok");
} finally {
  input.close();
}
