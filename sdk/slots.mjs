// Only tools/alpha.py runs this example against its disposable database.
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { playerClient, publicClient, RpcError } from "./index.ts";
import { loadSlot, prepareSlot } from "./slots.ts";

const port = Number(process.argv[2]);
const access = publicClient(port);
const register = () => access.call("auth.register", { name: "slots_" + randomBytes(8).toString("hex") });
const rejects = status => error => error instanceof RpcError && error.status === status;

try {
  const { id, name, secret, token } = await register();
  const owner = playerClient(port, token);
  const second = playerClient(port, (await access.call("auth.login", { name, secret })).token);
  const peer = playerClient(port, (await register()).token);
  const one = { position: { x: 2, y: 3 }, appearance: "teal", layout: ["left", "right"] };
  const two = { position: { x: 4, y: 7 }, appearance: "blue", layout: ["top"] };
  const first = prepareSlot(id, "first", one);
  const receipt = await owner.call("object.batch", first);
  assert.deepEqual(await second.call("object.batch", first), receipt);
  await owner.call("object.batch", prepareSlot(id, "second", two));
  const original = await loadSlot(owner, id, "first");
  const untouched = await loadSlot(second, id, "second");
  assert.deepEqual(original.data, one);
  assert.deepEqual(untouched.data, two);
  assert.throws(() => prepareSlot(id, "second", one, original));
  await assert.rejects(loadSlot(peer, id, "first"), rejects(404));
  await assert.rejects(peer.call("object.batch", first), rejects(403));

  // The second session changes only the last part. The two earlier edits must roll back.
  const layout = await second.call("object.put", {
    ...first.puts[2], version: original.versions[2], data: ["bottom"],
  });
  await assert.rejects(owner.call("object.batch", prepareSlot(id, "first", two, original)), rejects(409));
  const fresh = await loadSlot(owner, id, "first");
  assert.deepEqual(fresh.data, { ...one, layout: ["bottom"] });
  assert.deepEqual(fresh.versions, [...original.versions.slice(0, 2), layout.version]);
  const next = { ...two, layout: fresh.data.layout };
  await owner.call("object.batch", prepareSlot(id, "first", next, fresh));
  assert.deepEqual((await loadSlot(second, id, "first")).data, next);
  assert.deepEqual(await loadSlot(owner, id, "second"), untouched);
  console.log("SDK private slots, stale partial edit and independent saves OK");
} catch (error) {
  console.error(error instanceof RpcError ? error.message : "SDK slot assertion failed");
  process.exitCode = 1;
}
