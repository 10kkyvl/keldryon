import assert from "node:assert/strict";
import { env } from "node:process";
import { publicClient, playerClient } from "../index.ts";
import { rotateSecret, resumeRotation, type PendingRotation } from "../rotation.ts";

const port = Number(env.PORT);
const account = await publicClient(port).auth.register({ name: "example_rotate_ts" });
let pending: PendingRotation | undefined;
const failure = new Error("simulated local save failure");
await assert.rejects(rotateSecret(port, account, async record => {
  if (!("next" in record)) throw failure;
  pending = record;
}), error => error === failure);
assert(pending);
const recovered = await resumeRotation(port, pending, async () => {});
assert(recovered.changed);
const player = playerClient(port, recovered.credentials.token);
assert.equal((await player.auth.me({})).id, account.id);
// Only this throwaway test account is known to have no other devices.
const old = (await player.auth.sessions({})).sessions.filter(s => !s.current);
assert.equal(old.length, 1);
assert((await player.auth.revoke({id: old[0]!.id})).revoked);
assert((await player.auth.logout({})).revoked);
console.log("rotation=ok");
