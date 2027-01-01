import { operations, scopes } from "./operations.ts";

export type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
type Scalars = { string: string; number: number; boolean: boolean; json: Json };
type Fields<S> = {
  -readonly [K in keyof S as K extends `${string}?` ? never : K]: Decode<S[K]>;
} & {
  -readonly [K in keyof S as K extends `${infer Name}?` ? Name : never]?: Decode<S[K]>;
};

// A suffix on a field name means optional. On a scalar type it means nullable.
type Decode<S> =
  S extends keyof Scalars ? Scalars[S] :
  S extends `${infer Key extends keyof Scalars}?` ? Scalars[Key] | null :
  S extends readonly [infer Item] ? Decode<Item>[] :
  keyof S extends never ? Record<string, never> : Fields<S>;

export type Operation = keyof typeof operations;
export type Input<K extends Operation> = Decode<(typeof operations)[K]["input"]>;
export type Output<K extends Operation> = Decode<(typeof operations)[K]["output"]>;

type Role = (typeof scopes)[Operation];
type AllowedFor<R extends Role> = {
  [K in Operation]: (typeof scopes)[K] extends R ? K : never;
}[Operation];
type Public = AllowedFor<"public">;
type Admin = AllowedFor<"admin">;
type Server = AllowedFor<"server">;
type Player = AllowedFor<"player">;

// Keep the small Client interface so existing custom transports still type-check.
export type Sdk<Allowed extends Operation> = Client<Allowed> & {
  readonly [Group in Allowed extends `${infer Prefix}.${string}` ? Prefix : never]: {
    readonly [K in Allowed as K extends `${Group}.${infer Method}` ? Method : never]:
      (input: Input<K>) => Promise<Output<K>>;
  };
};

export interface Client<Allowed extends Operation> {
  call<K extends Allowed>(operation: K, input: Input<NoInfer<K>>): Promise<Output<K>>;
}

export class RpcError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(status: number, code: string) {
    super(`RPC failed (${status}, ${code})`);
    this.name = "RpcError";
    this.status = status;
    this.code = code;
  }
}

// Never copy arbitrary server text into exceptions, even from the error field.
const serverCodes = new Set([
  "invalid_input", "unauthorized", "forbidden", "admin_disabled", "not_found", "ticket_expired",
  "conflict", "object_limit", "too_large", "json_required", "rate_limited",
  "not_owner", "region_unavailable", "capacity_full", "budget_exceeded", "queue_full", "database_disabled", "unavailable",
]);

type Shape = string | readonly [Shape] | { readonly [key: string]: Shape };

function checkJsonValue(_: string, value: unknown): unknown {
  if (typeof value === "number" && (!Number.isFinite(value) || Math.abs(value) > Number.MAX_SAFE_INTEGER)) {
    throw new RangeError();
  }
  if (["undefined", "function", "symbol"].includes(typeof value)) throw new TypeError();
  return value;
}

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

// Check parsed JSON so inherited properties cannot satisfy required fields.
function matches(value: unknown, shape: Shape): boolean {
  if (typeof shape === "string") {
    if (value === null && shape.endsWith("?")) return true;
    const kind = shape.replace(/\?$/, "");
    if (kind === "json") return true;
    if (kind === "number") {
      return typeof value === "number" && Math.abs(value) <= Number.MAX_SAFE_INTEGER;
    }
    return typeof value === kind;
  }
  if (Array.isArray(shape)) {
    return Array.isArray(value) && value.every(item => matches(item, shape[0]));
  }
  if (!record(value)) return false;
  let remaining = Object.keys(value).length;
  for (const [field, type] of Object.entries(shape)) {
    const name = field.replace(/\?$/, "");
    if (Object.hasOwn(value, name)) {
      if (!matches(value[name], type)) return false;
      remaining--;
    } else if (!field.endsWith("?")) return false;
  }
  return remaining === 0;
}

function encode(input: unknown, shape: Shape): string {
  try {
    const body = JSON.stringify(input, checkJsonValue);
    if (matches(JSON.parse(body), shape)) return body;
  } catch {
    // Serialization errors may contain fields from the caller's data.
  }
  throw new RpcError(0, "invalid_input");
}

async function readReply(response: Response): Promise<string> {
  const limit = 4 * 1024 * 1024;
  const reader = response.body?.getReader();
  if (!reader) throw new RpcError(response.status, "invalid_response");
  const decoder = new TextDecoder("utf-8", { fatal: true });
  let length = 0;
  let text = "";
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (!done) length += value.byteLength;
      if (length > limit) throw new RpcError(response.status, "invalid_response");
      try {
        text += decoder.decode(value, { stream: !done });
      } catch {
        throw new RpcError(response.status, "invalid_response");
      }
      if (done) return text;
    }
  } catch (error) {
    if (error instanceof RpcError) await reader.cancel();
    throw error;
  } finally {
    reader.releaseLock();
  }
}

function bindMethods<K extends Operation>(base: Client<K>, role: Role): Sdk<K> {
  const groups: Record<string, Record<string, unknown>> = Object.create(null);
  for (const name of Object.keys(scopes) as Operation[]) {
    if (scopes[name] !== role) continue;
    const [group, method] = name.split(".") as [string, string];
    const bucket = groups[group] ??= Object.create(null);
    bucket[method] = (input: Input<K>) => base.call(name as K, input);
  }
  return Object.assign(base, groups) as Sdk<K>;
}

/** A local port or an explicit HTTPS origin from the game's configuration. */
export type Endpoint = number | string;

export function origin(endpoint: Endpoint): string {
  if (typeof endpoint === "number" && Number.isInteger(endpoint) && endpoint >= 1 && endpoint <= 65535) {
    return "http://127.0.0.1:" + endpoint;
  }
  if (typeof endpoint === "string" && endpoint.length <= 267) {
    const fields = /^https:\/\/([a-zA-Z0-9.-]+)(?::([1-9][0-9]{0,4}))?$/.exec(endpoint);
    const host = fields?.[1];
    if (host && host.length <= 253 && Number(fields[2] ?? "443") <= 65535
        && host.split(".").every(label => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/i.test(label))) {
      try {
        const url = new URL(endpoint);
        // Reject noncanonical IP spellings and alternate authority syntax.
        if (url.hostname === host.toLowerCase()) return url.origin;
      } catch { /* Report the same error for every invalid destination. */ }
    }
  }
  throw new RpcError(0, "invalid_port");
}

function client<Allowed extends Operation>(
  port: Endpoint, role: Role, token?: string, deadline?: AbortSignal,
): Sdk<Allowed> {
  const base = origin(port);
  if (typeof port === "string" && (role === "admin" || role === "server")) {
    throw new RpcError(0, "invalid_operation");
  }
  const format = role === "server" ? /^arena_[a-f0-9]{64}$/ : role === "player" ? /^[a-f0-9]{64}$/ : /^[A-Za-z0-9_-]{32,128}$/;
  if (role !== "public" && (typeof token !== "string" || !format.test(token))) {
    throw new RpcError(0, "invalid_credentials");
  }
  return bindMethods<Allowed>({
    async call<K extends Allowed>(operation: K, input: Input<NoInfer<K>>): Promise<Output<K>> {
      if (typeof operation !== "string" || !Object.hasOwn(operations, operation)
        || scopes[operation] !== role) {
        throw new RpcError(0, "invalid_operation");
      }
      const spec = operations[operation];
      const body = encode(input, spec.input);
      const headers = new Headers({ "Content-Type": "application/json" });
      if (token) headers.set("Authorization", "Bearer " + token);
      const timeout = AbortSignal.timeout(6000);
      const signal = deadline ? AbortSignal.any([timeout, deadline]) : timeout;
      let status = 0;
      let text: string;
      try {
        const response = await fetch(`${base}/v1/rpc/${operation}`, {
          method: "POST", headers, body, signal,
          credentials: "omit", cache: "no-store", redirect: "error",
        });
        status = response.status;
        text = await readReply(response);
      } catch (error) {
        if (error instanceof RpcError) throw error;
        if (signal.aborted) throw new RpcError(status, "timeout");
        throw new RpcError(status, "transport");
      }
      let result: unknown;
      try {
        result = JSON.parse(text, checkJsonValue);
      } catch {
        throw new RpcError(status, "invalid_response");
      }
      if (status === 200 && matches(result, spec.output)) return result as Output<K>;
      if (status >= 400 && record(result) && typeof result.error === "string"
        && serverCodes.has(result.error) && Object.keys(result).length === 1) {
        throw new RpcError(status, result.error);
      }
      throw new RpcError(status, "invalid_response");
    },
  }, role);
}

export function publicClient(port: Endpoint): Sdk<Public> {
  return client(port, "public");
}

export function playerClient(port: Endpoint, token: string, deadline?: AbortSignal): Sdk<Player> {
  return client(port, "player", token, deadline);
}

export function adminClient(port: number, key: string): Sdk<Admin> {
  return client(port, "admin", key);
}

export function serverClient(port: number, key: string): Sdk<Server> {
  return client(port, "server", key);
}
