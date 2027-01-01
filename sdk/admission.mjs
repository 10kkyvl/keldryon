// Use a fresh listener with source limits enabled. Each guest costs a ticket and an upgrade.
import assert from "node:assert/strict";
import { openRecoverableGuest } from "./guest.ts";

const port = Number(process.argv[2]);
const host = await openRecoverableGuest(port);
try {
  host.send({ op: "create" });
  assert.equal((await host.next()).event, "joined");
} finally {
  await host.close();
}
for (let i = 0; i < 11; i++) {
  const guest = await openRecoverableGuest(port);
  await guest.close();
}
await assert.rejects(host.resume(), { code: "rate_limited" });
await assert.rejects(openRecoverableGuest(port), { code: "rate_limited" });
console.log("Guest admission OK: resume and ticket limits reported separately from transport loss");
