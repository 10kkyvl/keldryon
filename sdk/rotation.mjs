// Live loopback requests. Suppress a response only after the real server committed.
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { playerClient, publicClient, RpcError } from "./index.ts";
import { rotateSecret, resumeRotation } from "./rotation.ts";

const port = Number(process.argv[2]);
const client = publicClient(port);
const register = () => client.call("auth.register", { name: "rotate_" + randomBytes(8).toString("hex") });
const login = ({ name, secret }) => client.call("auth.login", { name, secret });

async function loseResponse(operation, action) {
  const send = globalThis.fetch;
  let lost = false;
  globalThis.fetch = async (url, options) => {
    const response = await send(url, options);
    if (url.endsWith("/" + operation) && response.status === 200) {
      await response.arrayBuffer();
      lost = true;
      throw new Error("Simulated disconnect");
    }
    return response;
  };
  try {
    await assert.rejects(action(), error => error instanceof RpcError && error.code === "transport");
    assert.ok(lost);
  } finally {
    globalThis.fetch = send;
  }
}

try {
  // In-memory stand-in for the app's secure, atomic credential store.
  let saved = await register();
  const save = async record => { saved = structuredClone(record); };
  const rotate = () => rotateSecret(port, saved, save);
  await loseResponse("auth.rotate_begin", rotate);
  assert.ok(!("next" in saved));
  assert.equal((await login(saved)).id, saved.id);

  saved = await register();
  const original = saved;
  await loseResponse("auth.rotate_confirm", rotate);
  assert.ok(saved.secret === original.secret && saved.next !== original.secret);
  await assert.rejects(login(original), error => error instanceof RpcError && error.status === 401);
  const recovered = await resumeRotation(port, saved, save);
  assert.ok(recovered.changed && !("next" in saved));
  assert.equal((await login(saved)).id, original.id);
  assert.equal((await playerClient(port, saved.token).call("auth.me", {})).id, original.id);

  // Failed storage must never be followed by a confirm.
  const before = saved;
  await assert.rejects(
    rotateSecret(port, before, async () => { throw new Error("Storage unavailable"); }),
    /Storage unavailable/,
  );
  assert.equal((await login(before)).id, before.id);
  await playerClient(port, before.token).call("auth.logout", {});

  saved = await register();
  const previous = saved;
  await assert.rejects(rotateSecret(port, previous, async record => {
    await save(record);
    throw new Error("Interrupted after save");
  }), /Interrupted after save/);
  await playerClient(port, previous.token).call("auth.logout", {});
  const expired = await resumeRotation(port, saved, save);
  assert.ok(!expired.changed && saved.secret === previous.secret);
  const fresh = await rotate();
  assert.ok(fresh.changed && saved.secret !== previous.secret && !("next" in saved));
  assert.equal((await login(saved)).id, previous.id);

  // A crash between the committed change and the last storage write also recovers.
  const confirmed = saved;
  await assert.rejects(rotateSecret(port, confirmed, async record => {
    if (!("next" in record)) throw new Error("Final write interrupted");
    await save(record);
  }), /Final write interrupted/);
  assert.ok("next" in saved);
  await assert.rejects(login(confirmed), error => error instanceof RpcError && error.status === 401);
  const proposed = saved.next;
  const resumed = await resumeRotation(port, saved, save);
  assert.ok(resumed.changed && saved.secret === proposed);
  assert.equal((await login(saved)).id, confirmed.id);
  console.log("SDK staged secret change, response loss, storage failure and resume OK");
} catch (error) {
  console.error(error instanceof RpcError ? error.message : "SDK rotation assertion failed");
  process.exitCode = 1;
}
