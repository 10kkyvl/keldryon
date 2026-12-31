import assert from "node:assert/strict";
import { once } from "node:events";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { test } from "node:test";
import { playerClient, RpcError } from "../fixtures/compat/v1/index.ts";
import { operations } from "../fixtures/compat/v1/operations.ts";

test("the pinned contract describes the installed SDK", () => {
  const snapshot = new URL("../fixtures/compat/v1/rpc.json", import.meta.url);
  assert.deepEqual(operations, JSON.parse(readFileSync(snapshot, "utf8")));
});

test("the installed client rejects even an extra response field", async t => {
  const profile = { id: 1, name: "sample" };
  let output = profile;
  const server = createServer((req, res) => {
    req.resume();
    res.end(JSON.stringify(output));
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server[Symbol.asyncDispose]());
  const old = playerClient(server.address().port, "a".repeat(64));
  assert.deepEqual(await old.call("auth.me", {}), profile);
  output = { ...profile, tag: "additional" };
  await assert.rejects(old.call("auth.me", {}), error =>
    error instanceof RpcError && error.code === "invalid_response" && error.status === 200);
});
