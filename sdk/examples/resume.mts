import assert from "node:assert/strict";
import { openRecoverableGuest } from "../guest.ts";

const port = Number(process.env.PORT);
const host = await openRecoverableGuest(port);
let peer = await openRecoverableGuest(port);
try {
  host.send({ op: "create" });
  const joined = await host.next();
  assert.equal(joined.event, "joined");
  const room = joined.room;
  peer.send({ op: "join", room });
  assert.equal((await peer.next()).event, "joined");
  const id = peer.id;
  await peer.close();

  async function publish(seq: number) {
    host.send({ op: "say", room, seq, text: "step " + seq });
    const echo = await host.next();
    assert.ok(echo.event === "message" && echo.seq === seq);
  }
  await publish(1);
  await publish(2);
  peer = await peer.resume();
  assert.ok(peer.id === id && !peer.gap);
  for (const seq of [1, 2]) {
    const message = await peer.next();
    assert.ok(message.event === "message" && message.seq === seq && message.cursor === seq);
  }

  const command = { op: "say", room, text: "ready", seq: peer.nextSequence } as const;
  peer.send(command);
  assert.equal((await host.next()).event, "message");
  // The server accepted the command, but the sender has not read its echo.
  await peer.close();
  peer = await peer.resume();
  assert.equal(peer.nextSequence, 2);
  const replay = await peer.next();
  assert.ok(replay.event === "message" && replay.from === id && replay.cursor === 3);
  peer.send(command);
  const error = await peer.next();
  assert.ok(error.event === "error" && error.code === "invalid_sequence");
  await peer.close();
  for (let seq = 3; seq <= 11; seq++) await publish(seq);
  peer = await peer.resume();
  assert.ok(peer.gap && peer.cursor === 12 && peer.nextSequence === 2);
  // The host supplies the current state here. Real games need their own snapshot.
  await publish(12);
  const state = await peer.next();
  assert.ok(state.event === "message" && state.text === "step 12" && state.cursor === 13);
  peer.send({ op: "leave" });
  assert.equal((await peer.next()).event, "left");
  assert.equal(peer.gap, false);
  peer.send({ op: "create" });
  assert.equal((await peer.next()).event, "joined");
  assert.ok(!peer.gap && peer.cursor === 0 && peer.nextSequence === 1);
  peer.send({ op: "leave" });
  assert.equal((await peer.next()).event, "left");
  await peer.close();
  await assert.rejects(peer.resume(), { code: "invalid_resume" });
  peer = await openRecoverableGuest(port);
  assert.notEqual(peer.id, id);
  peer.send({ op: "join", room });
  const switched = await peer.next();
  assert.ok(switched.event === "joined" && switched.cursor === 13 && switched.next === 1);
  peer.send({ op: "leave" });
  assert.equal((await peer.next()).event, "left");
  host.send({ op: "leave" });
  assert.equal((await host.next()).event, "left");
} finally {
  await Promise.all([host.close(), peer.close()]);
}
console.log("resume=ok");
