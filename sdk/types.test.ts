import { loadSlot } from "./slots.ts";
import { adminClient, playerClient, publicClient } from "./index.ts";
import type { Input, Output } from "./index.ts";

// Compile only. Each expected error must remain a type error.
async function check(port: number, key: string) {
  const access = publicClient(port);
  const account = await access.call("auth.register", { name: "sample" });
  const player = playerClient(port, account.token);
  const admin = adminClient(port, key);
  const input: Input<"object.put"> = {
    owner_id: account.id, version: 0, name: "stats", data: [true, null, { hits: 3 }],
  };
  const saved: Output<"object.put"> = await player.call("object.put", input);
  const nextVersion: number = saved.version;
  // Existing callers can pass a minimal transport with only call().
  await loadSlot({ call: player.call }, account.id, "first");
  const profile = await player.profile.get({ owner_id: account.id });
  const profileVersion: number = profile.version;
  // @ts-expect-error Player methods never include the admin namespace
  await player.admin.budget({});
  // @ts-expect-error Named methods check fields too
  await player.profile.get({ owner_id: "bad" });
  // @ts-expect-error auth is split between two roles
  await access.auth.logout({});
  const page = await admin.call("admin.players", { prefix: "sa" });
  const next: number | null = page.next;
  const disabled: boolean[] = page.players.map(row => row.disabled);
  const listing = await player.call("object.list", { owner_id: account.id, limit: 8 });
  const cursor: string | null = listing.next;

  const lease = await player.call("match.route", { match_id: 2 });
  const holder: string | null = lease.owner;
  const cents: number = (await admin.call("admin.budget", {})).cap_cents;
  // @ts-expect-error Player credentials are never accepted for capacity changes
  await player.call("admin.limit", { enabled: true, revision: 0, cap_cents: 100 });
  // @ts-expect-error A reservation requires the quoted amount and policy revision
  await admin.call("admin.reserve", { period: "2030-05", request_id: "a" });

  // @ts-expect-error Missing owner
  await player.call("profile.get", {});
  // @ts-expect-error Wrong field type
  await player.call("profile.get", { owner_id: "seven" });
  // @ts-expect-error An empty request accepts no fields
  await player.call("auth.me", { owner_id: account.id });
  // @ts-expect-error A session key is not an administrator credential
  await player.call("admin.players", {});
  // @ts-expect-error Administrator credentials cannot be used on player routes
  await admin.call("wallet.get", {});
  // @ts-expect-error Anonymous client cannot use a player route
  await access.call("auth.me", {});
  // @ts-expect-error Wrong nested result type
  const id: string = page.players[0]!.id;
  // @ts-expect-error Cursor can be null
  const rank: number = (await player.call("leaderboard.me", {})).rank;
  const login = await access.call("auth.login", { name: account.name, secret: account.secret });
  // @ts-expect-error Registration secret is not part of a login response
  const secret = login.secret;
}

import { openGuest } from "./guest.ts";

async function room(port: number) {
  const guest = await openGuest(port);
  guest.send({ op: "create" });
  const joined = await guest.next();
  if (joined.event === "joined") {
    guest.send({ op: "say", room: joined.room, text: "hello" });
    // @ts-expect-error Only the server assigns the sender.
    guest.send({ op: "say", room: joined.room, text: "hello", from: guest.id });
  }
  await guest.close();
}

import { openArena, openActiveArena } from "./arena.ts";

async function race(port: number, token: string, match: number) {
  const seat = await playerClient(port, token).arena.ticket({ match_id: match });
  const worker = await openArena(match, seat, new Map([["local", port]]));
  worker.send(true);
  // @ts-expect-error Guest commands cannot be sent to a race
  worker.send({ op: "leave" });
  // @ts-expect-error An allocated worker does not accept command numbers
  worker.send(true, 1);
  const active = await openActiveArena(port, token, match);
  const state = await active.next();
  if (state.ready) active.send(true, state.accepted[state.seat] + 1);
  // @ts-expect-error Resumable Arena commands require a sequence number
  active.send(false);
  worker.close();
  active.close();
}
