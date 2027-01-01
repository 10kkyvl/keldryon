// A local TCP relay fragments responses without inspecting headers or bodies.
// Pause right before an echo, then deliver either the whole frame or a prefix.
import assert from "node:assert/strict";
import { once } from "node:events";
import { connect, createServer } from "node:net";
import { setImmediate } from "node:timers/promises";
import { openRecoverableGuest } from "./guest.ts";

const port = Number(process.argv[2]);
const loopback = "127.0.0.1";
const live = new Set();
let active;
const relay = createServer(client => {
  const upstream = connect(port, loopback);
  const closed = socket => new Promise(resolve => socket.once("close", resolve));
  const link = { cut: false, done: Promise.all([closed(client), closed(upstream)]) };
  active = link;
  live.add(link);
  link.done.then(() => live.delete(link));
  client.on("error", () => client.destroy());
  client.once("close", () => {
    link.gate?.resolve();
    upstream.destroy();
  });
  client.pipe(upstream);
  async function forward() {
    try {
      for await (const chunk of upstream) {
        if (link.gate) await link.gate.promise;
        if (link.cut) {
          // Less than a frame header. No complete echo can reach the guest.
          client.end(chunk.subarray(0, 1));
          return;
        }
        for (let i = 0; i < chunk.length && !client.destroyed; i += 7) {
          await new Promise((resolve, reject) => {
            client.write(chunk.subarray(i, i + 7), err => err ? reject(err) : resolve());
          });
          await setImmediate();
        }
      }
      client.end();
    } catch {
      client.destroy();
    }
  }
  void forward();
});

async function exercise(cut) {
  const host = await openRecoverableGuest(relay.address().port);
  const neighbor = await openRecoverableGuest(port);
  let player = await openRecoverableGuest(relay.address().port);
  const result = [];
  try {
    host.send({ op: "create" });
    const joined = await host.next();
    assert.equal(joined.event, "joined");
    const room = joined.room;
    neighbor.send({ op: "create" });
    const other = await neighbor.next();
    assert.ok(other.event === "joined" && other.room !== room);
    player.send({ op: "join", room });
    assert.equal((await player.next()).event, "joined");
    const id = player.id;
    const command = { op: "say", seq: 1, room, text: "go" };
    const link = active;
    link.gate = Promise.withResolvers();
    player.send(command);
    const observed = await host.next();
    assert.ok(observed.event === "message" && observed.from === id && observed.cursor === 1);
    // The unfaulted peer confirms the write while this client has read nothing.
    assert.equal(player.cursor, 0);
    link.cut = cut;
    link.gate.resolve();
    if (cut) {
      await assert.rejects(player.next(), { code: "transport" });
      assert.equal(player.cursor, 0);
    } else {
      const echo = await player.next();
      assert.equal(echo.cursor, 1);
      result.push(echo.cursor);
    }
    neighbor.send({ op: "say", seq: 1, room: other.room, text: "control" });
    const control = await neighbor.next();
    assert.ok(control.event === "message" && control.from === neighbor.id);
    host.send({ op: "say", room, seq: 1, text: "next" });
    assert.equal((await host.next()).cursor, 2);
    if (cut) {
      player = await player.resume();
      assert.ok(!player.gap && player.id === id && player.nextSequence === 2);
      const recovered = await player.next();
      assert.ok(recovered.event === "message" && recovered.from === id);
      result.push(recovered.cursor);
    }
    const next = await player.next();
    assert.ok(next.event === "message" && next.from === host.id);
    result.push(next.cursor);
    player.send(command);
    assert.deepEqual(await player.next(), { event: "error", code: "invalid_sequence" });
    player.send({ ...command, seq: 2 });
    assert.equal((await host.next()).cursor, 3);
    result.push((await player.next()).cursor);
    for (const guest of [player, host, neighbor]) {
      guest.send({ op: "leave" });
      assert.equal((await guest.next()).event, "left");
    }
    return result;
  } finally {
    await Promise.all([player.close(), host.close(), neighbor.close()]);
  }
}

relay.listen(0, loopback);
await once(relay, "listening");
try {
  const reference = await exercise(false);
  assert.deepEqual(reference, [1, 2, 3]);
  for (let trial = 0; trial < 2; trial++) assert.deepEqual(await exercise(true), reference);
} finally {
  await relay[Symbol.asyncDispose]();
  await Promise.all(Array.from(live, link => link.done));
}
assert.equal(live.size, 0);
console.log("Room recovery OK: fragmented control, dropped echo twice, cursors 1 2 3");
