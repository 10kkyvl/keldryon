import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { env } from "node:process";
import { playerClient, publicClient, RpcError } from "../index.ts";
import { openGuest } from "../guest.ts";
import { routedMove } from "../routing.ts";

const [name, secret] = readFileSync(0, "utf8").trim().split(" ");
const a = env.EDGE_A!, entry = env.NODE_A!;
const { token } = await publicClient(a).auth.login({ name: name!, secret: secret! });
const player = playerClient(a, token);
const { id } = await player.auth.me({});
assert.equal((await player.profile.get({ owner_id: id })).owner_id, id);
const guest = await openGuest(a);
try {
  guest.send({ op: "create" });
  assert.equal((await guest.next()).event, "joined");
} finally {
  await guest.close();
}
await assert.rejects(playerClient(env.EDGE_BAD!, token).auth.me({}),
  e => e instanceof RpcError && e.code === "transport");
const nodes = new Map([[entry, a]]);
const move = { match_id: Number(env.MATCH_ID), version: 0, take: 1 };
await assert.rejects(routedMove(nodes, entry, token, move),
  e => e instanceof RpcError && e.code === "unknown_node");
nodes.set(env.NODE_B!, env.EDGE_B!);
const result = await routedMove(nodes, entry, token, move);
assert.equal(result.source, "snapshot");
assert.equal(result.snapshot.version, 1);
assert.equal(result.snapshot.last_take, 1);
console.log("edge=ok");
