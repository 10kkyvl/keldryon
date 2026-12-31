import assert from "node:assert/strict";
import { once } from "node:events";
import { createServer } from "node:http";
import { test } from "node:test";
import { adminClient, playerClient, publicClient, RpcError } from "./index.ts";

const token = "a".repeat(64);
const key = "b".repeat(32);

async function listen(t, handler) {
  const server = createServer(handler);
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server[Symbol.asyncDispose]());
  return server.address().port;
}

function fails(status, code) {
  return error => error instanceof RpcError && error.status === status && error.code === code;
}

test("clients restrict operations and credentials before sending", async t => {
  const calls = [];
  const port = await listen(t, (request, response) => {
    const auth = request.headers.authorization;
    calls.push([request.url, auth === undefined, auth === "Bearer " + key]);
    request.resume();
    response.end(JSON.stringify(request.url.endsWith("auth.login")
      ? { name: "sample", id: 1, token }
      : { players: [], next: null }));
  });
  const access = publicClient(port);
  const player = playerClient(port, token);
  const admin = adminClient(port, key);
  assert.throws(() => playerClient(port, ""), fails(0, "invalid_credentials"));
  assert.throws(() => adminClient("123/path", key), fails(0, "invalid_port"));
  await assert.rejects(access.call("auth.me", {}), fails(0, "invalid_operation"));
  await assert.rejects(admin.call("auth.login", {}), fails(0, "invalid_operation"));
  await assert.rejects(player.call("admin.players", {}), fails(0, "invalid_operation"));
  await assert.rejects(player.call("../admin.players", {}), fails(0, "invalid_operation"));
  await assert.rejects(player.call("auth.me", { id: 1 }), fails(0, "invalid_input"));
  const bad = { owner_id: 1, data: { count: NaN }, version: 0 };
  await assert.rejects(player.call("profile.put", bad), fails(0, "invalid_input"));
  await access.call("auth.login", { name: "sample", secret: token });
  assert.deepEqual(await admin.call("admin.players", {}), { players: [], next: null });
  assert.deepEqual(calls, [
    ["/v1/rpc/auth.login", true, false],
    ["/v1/rpc/admin.players", false, true],
  ]);
});

test("a 307 cannot forward the bearer or body, even on the same origin", async t => {
  let hits = 0;
  let usedToken = false;
  const port = await listen(t, (request, response) => {
    hits++;
    request.resume();
    if (request.url === "/v1/rpc/auth.me") {
      usedToken = request.headers.authorization === "Bearer " + token;
      response.writeHead(307, { Location: "/unexpected" });
    }
    response.end("{}");
  });
  await assert.rejects(playerClient(port, token).call("auth.me", {}), fails(0, "transport"));
  assert.ok(usedToken);
  assert.equal(hits, 1);
});

test("nested result drift, extra fields and malformed responses fail closed", async t => {
  const replies = [
    [200, JSON.stringify({ players: [{ id: null }], next: null })],
    [200, JSON.stringify({ players: [], next: null, extra: true })],
    [200, token],
    [500, JSON.stringify({ error: key })],
    [409, JSON.stringify({ error: "conflict" })],
  ];
  const port = await listen(t, (request, response) => {
    request.resume();
    const [status, body] = replies.shift();
    response.writeHead(status);
    response.end(body);
  });
  const admin = adminClient(port, key);
  for (const status of [200, 200, 200, 500]) {
    await assert.rejects(admin.call("admin.players", {}), fails(status, "invalid_response"));
  }
  await assert.rejects(admin.call("admin.players", {}), fails(409, "conflict"));
});

test("a dropped response body preserves the status and reports transport without retry", async t => {
  let hits = 0;
  const port = await listen(t, (request, response) => {
    hits++;
    request.resume();
    response.writeHead(200, { "Content-Length": 64, Connection: "close" });
    response.end('{"deleted":');
  });
  await assert.rejects(playerClient(port, token).call("profile.delete", { owner_id: 1, version: 2 }),
    fails(200, "transport"));
  assert.equal(hits, 1);
});

test("stored JSON rejects out-of-range numbers at any depth and preserves fractions", async t => {
  const numbers = ["9007199254740993", "1e400", "-9007199254740991", "0.25"];
  const port = await listen(t, (request, response) => {
    request.resume();
    response.end(`{"owner_id":1,"version":2,"data":{"values":[${numbers.shift()}]}}`);
  });
  const read = () => playerClient(port, token).call("profile.get", { owner_id: 1 });
  await assert.rejects(read(), fails(200, "invalid_response"));
  await assert.rejects(read(), fails(200, "invalid_response"));
  assert.deepEqual((await read()).data.values, [Number.MIN_SAFE_INTEGER]);
  assert.deepEqual((await read()).data.values, [0.25]);
});

test("generated namespaces use exactly the caller's operations", async t => {
  const { scopes } = await import("./operations.ts");
  const { serverClient } = await import("./index.ts");
  let count = 0;
  const port = await listen(t, (req, res) => {
    count++;
    assert.equal(req.url, "/v1/rpc/profile.get");
    req.resume();
    res.end(JSON.stringify({ owner_id: 7, version: 1, data: { level: 2 } }));
  });
  const clients = {
    public: publicClient(port), player: playerClient(port, token),
    admin: adminClient(port, key), server: serverClient(port, "arena_" + token),
  };
  for (const [name, role] of Object.entries(scopes)) {
    const [group, method] = name.split(".");
    for (const [kind, client] of Object.entries(clients)) {
      assert.equal(typeof client[group]?.[method], kind === role ? "function" : "undefined");
    }
  }
  assert.equal((await clients.player.profile.get({ owner_id: 7 })).data.level, 2);
  await assert.rejects(clients.player.profile.get({}), fails(0, "invalid_input"));
  assert.equal(count, 1);
});

test("an oversized RPC reply stops at the response limit", async t => {
  const port = await listen(t, (req, res) => {
    req.resume();
    res.end(JSON.stringify({owner_id: 7, version: 1, data: "x".repeat(4194304)}));
  });
  await assert.rejects(playerClient(port, token).call("profile.get", { owner_id: 7 }),
    fails(200, "invalid_response"));
});

test("a complete body with invalid UTF-8 is an invalid response", async t => {
  const port = await listen(t, (req, res) => {
    req.resume();
    res.end(Buffer.from([0xff]));
  });
  await assert.rejects(playerClient(port, token).auth.me({}), fails(200, "invalid_response"));
});
