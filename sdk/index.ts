import { operations } from "./operations.ts";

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

type Public = "auth.register" | "auth.login" | "auth.login_external";
type Admin = Extract<Operation, `admin.${string}`>;
type Server = Extract<Operation, `server.${string}`>;
type Player = Exclude<Operation, Public | Admin | Server>;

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
  "invalid_input", "unauthorized", "forbidden", "admin_disabled", "not_found",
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

function scope(operation: Operation) {
  if (operation === "auth.register" || operation === "auth.login" || operation === "auth.login_external") return "public";
  if (operation.startsWith("server.")) return "server";
  return operation.startsWith("admin.") ? "admin" : "player";
}

function client<Allowed extends Operation>(
  port: number, role: ReturnType<typeof scope>, token?: string, deadline?: AbortSignal,
): Client<Allowed> {
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw new RpcError(0, "invalid_port");
  }
  const format = role === "server" ? /^arena_[a-f0-9]{64}$/ : role === "player" ? /^[a-f0-9]{64}$/ : /^[A-Za-z0-9_-]{32,128}$/;
  if (role !== "public" && (typeof token !== "string" || !format.test(token))) {
    throw new RpcError(0, "invalid_credentials");
  }
  return {
    async call<K extends Allowed>(operation: K, input: Input<NoInfer<K>>): Promise<Output<K>> {
      if (typeof operation !== "string" || !Object.hasOwn(operations, operation)
        || scope(operation) !== role) {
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
        const response = await fetch(`http://127.0.0.1:${port}/v1/rpc/${operation}`, {
          method: "POST", headers, body, signal,
          credentials: "omit", cache: "no-store", redirect: "error",
        });
        status = response.status;
        text = await response.text();
      } catch {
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
  };
}

export function publicClient(port: number): Client<Public> {
  return client(port, "public");
}

export function playerClient(port: number, token: string, deadline?: AbortSignal): Client<Player> {
  return client(port, "player", token, deadline);
}

export function adminClient(port: number, key: string): Client<Admin> {
  return client(port, "admin", key);
}

export function serverClient(port: number, key: string): Client<Server> {
  return client(port, "server", key);
}
