import { publicClient, playerClient } from "../index.ts";
import { env } from "node:process";

const port = Number(env.PORT);
const access = publicClient(port);
const account = await access.auth.register({ name: "example_sdk_ts" });
const player = playerClient(port, account.token);

try {
  const owner_id = account.id;
  const saved = await player.profile.put({ owner_id, version: 0, data: { level: 1 } });
  const profile = await player.profile.get({ owner_id });
  if (saved.version !== profile.version || profile.owner_id !== owner_id ||
      JSON.stringify(profile.data) !== '{"level":1}') {
    throw new Error("Unexpected profile");
  }
  console.log("level=1");
} finally {
  if (!(await player.auth.logout({})).revoked) throw new Error("Logout failed");
}
