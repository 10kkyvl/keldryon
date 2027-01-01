// Negative controls for tools/arena_clients.py on a fresh synthetic match.
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { readFileSync } from "node:fs";
import { env } from "node:process";
import { openArena } from "./arena.ts";
import { playerClient } from "./index.ts";

const player = playerClient(Number(env.PORT), readFileSync(0, "utf8").trim());
const match = Number(env.MATCH_ID);
const ticket = player.arena.ticket({ match_id: match });

if (env.CASE === "expired") {
  await assert.rejects(ticket, { status: 404, code: "ticket_expired" });
} else {
  const seat = await ticket;
  const ports = new Map([["local", Number(env.ARENA_PORT)]]);
  await assert.rejects(openArena(match, seat, new Map()), { code: "unknown_server" });
  await assert.rejects(openArena(match, seat, new Map([["local", 0]])), { code: "invalid_port" });
  const other = { server: seat.server, ticket: randomBytes(16).toString("hex") };
  await assert.rejects(openArena(match, other, ports), { status: 401, code: "invalid_ticket" });

  const arena = await openArena(match, seat, ports);
  try {
    assert.equal((await arena.next()).ticks, 0);
    async function pendingRead() {
      if (env.CASE === "transport") {
        arena.send(true);
        await arena.next();
      }
      return arena.next();
    }
    const pending = pendingRead();
    if (env.CASE === "cancelled") {
      arena.close();
      arena.close();
    }
    await assert.rejects(pending, { code: env.CASE });
    await assert.rejects(arena.next(), { code: env.CASE });
  } finally {
    arena.close();
  }
}
console.log("boundary=ok");
