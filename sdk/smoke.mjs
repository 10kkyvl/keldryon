// Run only from tools/alpha.py against its disposable database.
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { readFileSync } from "node:fs";
import { adminClient, playerClient, publicClient, RpcError } from "./index.ts";

const port = Number(process.argv[2]);
const register = () => publicClient(port).call("auth.register", {
  name: "sdk_" + randomBytes(8).toString("hex"),
});

const denied = error => error instanceof RpcError && error.status === 403 && error.code === "forbidden";
try {
  const account = await register();
  const owner = playerClient(port, account.token);
  const other = playerClient(port, (await register()).token);
  const key = { owner_id: account.id };
  const data = { level: 2, items: ["badge"] };
  const saved = await owner.call("profile.put", { ...key, version: 0, data });
  assert.ok(saved.version > 0);
  assert.deepEqual(saved, { ...key, version: saved.version, data });
  assert.deepEqual(await owner.call("profile.get", key), saved);
  await assert.rejects(other.call("profile.get", key), denied);
  await assert.rejects(other.call("profile.put", { ...saved, data: {} }), denied);
  assert.deepEqual(await owner.call("profile.get", key), saved);
  assert.deepEqual(await owner.call("auth.logout", {}), { revoked: true });
  await assert.rejects(owner.call("profile.get", key),
    error => error instanceof RpcError && error.status === 401 && error.code === "unauthorized");
  const admin = adminClient(port, readFileSync(0, "ascii"));
  const policy = await admin.call("admin.budget", {});
  assert.equal(policy.enabled, false);
  const allocation = {
    plan: "shared", units: 1, storage_gib: 10, backup_gib: 5, egress_gib: 5, ha: false,
  };
  const quote = await admin.call("admin.quote", allocation);
  assert.deepEqual(quote, {
    cpu_cents: 300, memory_cents: 150, db_cents: 100, storage_cents: 80, egress_cents: 10,
    backup_cents: 15, ha_cents: 0, total_cents: 655, slots: 1, cpu_milli: 250, memory_mib: 512,
  });
  const limit = await admin.call("admin.limit", {
    enabled: true, revision: policy.revision, cap_cents: policy.reserved_cents + quote.total_cents,
  });
  const reservation = {
    allocation, period: limit.period, revision: limit.revision,
    expected_cents: quote.total_cents, request_id: randomBytes(16).toString("hex"),
  };
  const receipt = await admin.call("admin.reserve", reservation);
  assert.deepEqual(await admin.call("admin.reserve", reservation), receipt);
  await assert.rejects(admin.call("admin.reserve", {
    ...reservation, request_id: randomBytes(16).toString("hex"),
  }), e => e instanceof RpcError && e.status === 409 && e.code === "budget_exceeded");
  const current = await admin.call("admin.budget", {});
  assert.equal(current.threshold, 100);
  await admin.call("admin.limit", {
    enabled: false, revision: current.revision, cap_cents: current.cap_cents,
  });
  console.log("SDK profile isolation, logout, quote and idempotent reservation OK");
} catch (error) {
  console.error(error instanceof RpcError ? error.message : "SDK smoke assertion failed");
  process.exitCode = 1;
}
