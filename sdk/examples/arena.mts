import { readFileSync } from "node:fs";
import { env } from "node:process";
import { playerClient } from "../index.ts";
import { openArena, openActiveArena } from "../arena.ts";

// The local launcher passes only this player's session through a private pipe.
const token = readFileSync(0, "utf8").trim();
const port = Number(env.PORT);
const match = Number(env.MATCH_ID);
const player = playerClient(port, token);
const key = { match_id: match };
const ports = new Map([["local", Number(env.ARENA_PORT)]]);
const run = env.RUN === "1";
async function play() {
  if (env.ACTIVE === "1") {
    const arena = await openActiveArena(port, token, match);
    try {
      for (;;) {
        const state = await arena.next();
        if (state.terminal) return state;
        if (!state.ready) continue;
        const seq = state.accepted[state.seat] + 1;
        if (seq === 1 || (state.mode === "turn" && run)) arena.send(run, seq);
      }
    } finally {
      arena.close();
    }
  }

  const ticket = await player.arena.ticket(key);
  const arena = await openArena(match, ticket, ports);
  try {
    let state = await arena.next();
    arena.send(run);
    while (!state.terminal) state = await arena.next();
    return state;
  } finally {
    arena.close();
  }
}

const state = await play();
const pair = await player.match.get(key);
if (state.winner_id !== pair.first_id || state.positions[0] !== 10 || state.positions[1] !== 0) {
  throw new Error("Unexpected race result");
}
console.log("arena=ok");
