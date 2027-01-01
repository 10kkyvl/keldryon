import { type Endpoint } from "./index.ts";
import { playerClient, publicClient, RpcError, type Output } from "./index.ts";

export type Credentials = Output<"auth.register">;
export type PendingRotation = Credentials & { next: string; expires_at: number };
export type SaveCredentials = (record: Credentials | PendingRotation) => Promise<void>;
export type RotationResult = { credentials: Credentials; changed: boolean };

function checkIdentity(expected: Output<"auth.me">, actual: Output<"auth.me">) {
  if (expected.id !== actual.id || expected.name !== actual.name) {
    throw new RpcError(200, "invalid_response");
  }
}

function denied(error: unknown) {
  return error instanceof RpcError && error.status === 401 && error.code === "unauthorized";
}

// Save must atomically replace the local record and resolve only after durable storage.
export async function rotateSecret(
  port: Endpoint, current: Credentials, save: SaveCredentials,
): Promise<RotationResult> {
  const { token, secret } = current;
  const proposal = await playerClient(port, token).call("auth.rotate_begin", { secret });
  checkIdentity(current, proposal);
  const { id, name, expires_at } = proposal;
  const pending = { id, name, secret, token, next: proposal.secret, expires_at };
  await save({ ...pending });
  return resumeRotation(port, pending, save);
}

// Resume only the saved proposal. Repeating confirm cannot open another rotation.
export async function resumeRotation(
  port: Endpoint, pending: PendingRotation, save: SaveCredentials,
): Promise<RotationResult> {
  const { id, name, token, secret, next } = pending;
  let session: Output<"auth.login">;
  let changed = true;
  try {
    session = await playerClient(port, token).call("auth.rotate_confirm", { secret: next });
  } catch (error) {
    if (!denied(error)) throw error;
    // Committed confirm retires our token. Expiry or logout preserves the old login.
    const client = publicClient(port);
    try {
      session = await client.call("auth.login", { name, secret: next });
    } catch (error) {
      if (!denied(error)) throw error;
      session = await client.call("auth.login", { name, secret });
      changed = false;
    }
  }
  checkIdentity({ id, name }, session);
  const credentials = { id, name, token: session.token, secret: changed ? next : secret };
  await save({ ...credentials });
  return { credentials, changed };
}
