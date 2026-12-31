// Loopback example and fixture runner. Use tools/guest.py for a disposable server.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";
import { GuestError, openGuest } from "./guest.ts";

const port = Number(process.argv[2]);
const guests = [];
const rooms = new Map();
const failure = code => error => error instanceof GuestError && error.code === code;

function bind(value) {
  const packet = { ...value };
  if (typeof packet.room === "string") packet.room = rooms.get(packet.room);
  for (const key of ["id", "from"]) {
    if (key in packet) packet[key] = guests[packet[key] - 1].id;
  }
  return packet;
}

async function replay() {
  const fixture = new URL("../fixtures/v1/room.json", import.meta.url);
  for (const { client, send, expect } of JSON.parse(readFileSync(fixture))) {
    if (expect.event === "hello") {
      const guest = await openGuest(port);
      assert.ok(!guests.some(g => g.id === guest.id));
      guests.push(guest);
      assert.equal(guests.length, client);
      continue;
    }
    const guest = guests[client - 1];
    if (expect.code === "invalid_command") {
      // Exercise the SDK guard and inject the same bad wire frame below it.
      const command = typeof send === "string" ? send : bind(send);
      assert.throws(() => guest.send(command), failure("invalid_input"));
      const original = WebSocket.prototype.send;
      try {
        WebSocket.prototype.send = function () {
          original.call(this, typeof command === "string" ? command : JSON.stringify(command));
        };
        guest.send({ op: "leave" });
      } finally {
        WebSocket.prototype.send = original;
      }
    } else if (send) guest.send(bind(send));
    const packet = await guest.next();
    if (send?.op === "create" && expect.event === "joined") {
      assert.ok(!Array.from(rooms.values()).includes(packet.room));
      rooms.set(expect.room, packet.room);
    }
    assert.deepEqual(packet, bind(expect));
  }
  for (const room of rooms.values()) {
    guests[0].send({ op: "join", room });
    assert.deepEqual(await guests[0].next(), { event: "error", code: "no_room" });
  }
  const blocked = guests[0].next();
  await assert.rejects(guests[0].next(), failure("busy"));
  const rejection = assert.rejects(blocked, failure("closed"));
  await Promise.all([rejection, guests[0].close(), guests[0].close()]);
  const fresh = await openGuest(port);
  assert.ok(!guests.some(g => g.id === fresh.id));
  guests.push(fresh);
  console.log("Guest v1 fixture, two rooms, retired codes, repeat close and fresh identity OK");
}

async function expireTicket() {
  // Hold a real unused ticket until after the 30 s admission deadline.
  const original = globalThis.fetch;
  const response = await original(`http://127.0.0.1:${port}/v1/guest`, { method: "POST", redirect: "error" });
  const expired = await response.text();
  await delay(31_000);
  globalThis.fetch = async () => new Response(expired, { status: 201 });
  try {
    await assert.rejects(openGuest(port), failure("invalid_ticket"));
    console.log("Real 30-second ticket expiry OK");
  } finally {
    globalThis.fetch = original;
  }
}

try {
  if (process.argv.includes("--expired")) await expireTicket();
  await replay();
} catch (error) {
  console.error(error instanceof GuestError ? error.message : "Guest fixture assertion failed");
  process.exitCode = 1;
} finally {
  await Promise.all(guests.map(guest => guest.close()));
}
