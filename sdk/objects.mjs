// Run only against the disposable service from tools/alpha.py.
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { playerClient, publicClient, RpcError } from "./index.ts";

const port = Number(process.argv[2]);
const id = () => randomBytes(16).toString("hex");
const register = () => publicClient(port).call("auth.register", {
  name: "sdk_" + randomBytes(8).toString("hex"),
});

try {
  const account = await register();
  const writer = playerClient(port, account.token);
  const reader = playerClient(port, (await publicClient(port).call("auth.login", {
    name: account.name, secret: account.secret,
  })).token);
  const peer = playerClient(port, (await register()).token);
  const keys = { owner_id: account.id, names: ["z", "a"] };
  const read = async () => (await reader.call("object.get_many", keys)).items;
  const puts = keys.names.map((name, i) => ({
    name, owner_id: account.id, version: 0, data: { step: 0, extra: [null, i] }, public_read: i === 1,
  }));
  const request = { request_id: id(), puts };
  const receipt = await writer.call("object.batch", request);
  assert.deepEqual(await reader.call("object.batch", request), receipt);
  let current = await read();
  assert.deepEqual(current, puts.map((put, i) => ({ ...put, version: receipt.versions[i] })));
  await assert.rejects(peer.call("object.get_many", keys),
    error => error instanceof RpcError && error.status === 404 && error.code === "not_found");
  await assert.rejects(peer.call("object.batch", request),
    error => error instanceof RpcError && error.status === 403 && error.code === "forbidden");

  // Every racing snapshot must contain a complete old or complete new pair.
  for (let step = 1; step <= 12; step++) {
    const next = current.map(item => ({ ...item, data: { step } }));
    const [result, snapshot] = await Promise.all([
      writer.call("object.batch", { request_id: id(), puts: next }), read(),
    ]);
    const updated = next.map((item, i) => ({ ...item, version: result.versions[i] }));
    assert.deepEqual(snapshot, snapshot[0].data.step === step ? updated : current);
    current = updated;
  }
  assert.deepEqual(await writer.call("object.batch", request), receipt);
  assert.deepEqual(await read(), current);
  console.log("SDK atomic saves, replay and consistent multi-object reads OK");
} catch (error) {
  console.error(error instanceof RpcError ? error.message : "SDK object assertion failed");
  process.exitCode = 1;
}
