import { openGuest } from "../guest.ts";
import { env } from "node:process";
import assert from "node:assert/strict";

const port = Number(env.PORT);
const host = await openGuest(port);
try {
  host.send({ op: "create" });
  const first = await host.next();
  assert.equal(first.event, "joined");
  const peer = await openGuest(port);
  try {
    const room = first.room;
    peer.send({ op: "join", room });
    assert.deepEqual(await peer.next(), first);
    host.send({ op: "say", room, text: "hello" });
    const message = { event: "message", room, from: host.id, text: "hello" };
    assert.deepEqual(await host.next(), message);
    assert.deepEqual(await peer.next(), message);
    peer.send({ op: "leave" });
    assert.deepEqual(await peer.next(), { event: "left" });
  } finally {
    await peer.close();
  }
} finally {
  await host.close();
}
console.log("guest=ok");
