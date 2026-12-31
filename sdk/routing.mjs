// Two live processes with an injected loss on either side of the actual write.
import { strict as assert } from "node:assert";
import { readFileSync } from "node:fs";
import { randomBytes } from "node:crypto";
import { playerClient, publicClient, RpcError } from "./index.ts";
import { routedMove } from "./routing.ts";

const [left, right] = process.argv.slice(2).map(Number);
const realFetch = globalThis.fetch;
const fail = code => e => e instanceof RpcError && e.code === code;
const register = () => publicClient(left).call("auth.register", { name: "node_" + randomBytes(8).toString("hex") });
const settings = { region: "handoff", turn_seconds: 60, ruleset: "stride" };

if (process.argv[4] === "replacement") {
  const { token, match_id } = JSON.parse(readFileSync(0, "utf8"));
  const key = { match_id };
  const old = playerClient(left, token);
  const current = playerClient(right, token);
  const prior = await old.call("match.route", key);
  const fresh = await current.call("match.route", key);
  assert.equal(prior.owner, null);
  const addressBook = new Map([[prior.node, left], [fresh.node, right]]);
  const reply = await routedMove(addressBook, prior.node, token, { match_id, version: 0, take: 1 });
  assert.equal(reply.snapshot.version, 1);
  assert.equal((await old.call("match.route", key)).owner, fresh.node);
  assert.deepEqual(await current.call("match.get", key), reply.snapshot);
  console.log("A replaced generation routes an unowned match to its live successor OK");
} else try {
  const [a, b] = await Promise.all([register(), register()]);
  const x = playerClient(left, a.token);
  const y = playerClient(right, b.token);
  await x.call("queue.join", settings);
  const { match_id } = await y.call("queue.join", settings);
  const key = { match_id };
  await x.call("match.ready", { ...key, accept: true });
  await playerClient(left, b.token).call("match.ready", { ...key, accept: true });
  const l = (await x.call("match.route", key)).node;
  const r = (await y.call("match.route", key)).node;
  const nodes = new Map([[l, left], [r, right]]);
  const move = version => ({ match_id, version, take: 3 });
  await assert.rejects(routedMove(new Map([[r, right]]), r, a.token, move(0)), fail("unknown_node"));
  let count = 0;
  globalThis.fetch = async url => {
    count++;
    assert.ok(url.endsWith("/match.route"));
    const node = new URL(url).port === String(left) ? l : r;
    return Response.json({ node, owner: node === l ? r : l, epoch: 1, expires_at: 1 });
  };
  await assert.rejects(routedMove(nodes, r, a.token, move(0)), fail("route_loop"));
  assert.equal(count, 2);
  globalThis.fetch = async (_, { signal }) => new Promise((_, reject) => {
    const timer = setTimeout(() => reject(new Error("missed total deadline")), 1000);
    signal.addEventListener("abort", () => {
      clearTimeout(timer);
      reject(signal.reason);
    }, { once: true });
  });
  await assert.rejects(routedMove(nodes, l, a.token, move(0), 50), fail("timeout"));
  globalThis.fetch = realFetch;
  const one = await routedMove(nodes, r, a.token, move(0));
  assert.equal(one.snapshot.version, 1);
  // After the first process's two-second write lease, the next move claims the second.
  while ((await y.call("match.route", key)).owner !== null) {
    await new Promise(resolve => setTimeout(resolve, 60));
  }
  await y.call("match.move", move(1));
  await assert.rejects(x.call("match.move", move(2)), fail("not_owner"));
  for (const [version, player, after] of [[2, a, false], [3, b, true]]) {
    const path = [];
    let moves = 0;
    globalThis.fetch = async (url, options) => {
      const op = new URL(url).pathname.split("/").pop();
      path.push(op);
      if (op === "match.move" && ++moves === 1) {
        if (after) {
          const committed = await realFetch(url, options);
          assert.equal(committed.status, 200);
          await committed.arrayBuffer();
        }
        throw new TypeError("simulated response loss");
      }
      return realFetch(url, options);
    };
    const result = await routedMove(nodes, l, player.token, move(version));
    assert.equal(result.source, after ? "snapshot" : "reply");
    assert.equal(result.snapshot.version, version + 1);
    assert.equal(path[path.indexOf("match.move") + 1], "match.get");
    assert.equal(moves, after ? 1 : 2);
    globalThis.fetch = realFetch;
  }
  assert.equal((await x.call("match.get", key)).winner_id, b.id);
  assert.equal((await y.call("wallet.get", {})).coins, 10);
  assert.equal((await y.call("wallet.history", {})).items.length, 1);
  console.log("Live two-node routing, bounded loop, simulated loss before and after commit, one win OK");
} finally {
  globalThis.fetch = realFetch;
}
