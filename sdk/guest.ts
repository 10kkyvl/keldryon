// Node 26, loopback only. Never put a ticket in a URL or an error.
import { upgrade } from "./upgrade.mjs";

export type GuestCommand =
  | { op: "create" } | { op: "join"; room: string }
  | { op: "say"; room: string; text: string } | { op: "leave" };

const rejections = [
  "invalid_command", "invalid_text", "already_joined", "no_room",
  "not_member", "room_full", "room_limit", "unavailable",
] as const;

export type GuestEvent =
  | { event: "joined"; room: string } | { event: "left" }
  | { event: "message"; room: string; from: number; text: string }
  | { event: "error"; code: (typeof rejections)[number] };

type Failure =
  | "invalid_port" | "ticket_limit" | "invalid_ticket" | "unavailable"
  | "session_expired" | "transport" | "closed" | "timeout" | "invalid_response"
  | "invalid_input" | "busy" | "overflow";

export class GuestError extends Error {
  readonly code: Failure;

  constructor(code: Failure) {
    super(`Guest connection failed (${code})`);
    this.name = "GuestError";
    this.code = code;
  }
}

export interface Guest {
  readonly id: number;
  send(command: GuestCommand): void;
  next(): Promise<GuestEvent>;
  close(): Promise<void>;
}

type Hello = { event: "hello"; id: number };
type Packet = GuestEvent | Hello;
const validId = (value: unknown) =>
  typeof value === "number" && Number.isSafeInteger(value) && value > 0;

function decode(raw: unknown): Packet {
  if (typeof raw === "string" && raw.length <= 8192) {
    const value = JSON.parse(raw);
    const size = Object.keys(value).length;
    const room = typeof value.room === "string" && /^[a-f0-9]{32}$/.test(value.room);
    switch (value.event) {
      case "hello": if (size === 2 && validId(value.id)) return value; break;
      case "joined": if (size === 2 && room) return value; break;
      case "left": if (size === 1) return value; break;
      case "message":
        if (size === 4 && room && validId(value.from) && typeof value.text === "string") return value;
        break;
      case "error": if (size === 2 && rejections.includes(value.code)) return value; break;
    }
  }
  throw new GuestError("invalid_response");
}

function encode(command: GuestCommand): string {
  try {
    const raw = JSON.stringify(command);
    const value = JSON.parse(raw);
    const size = Object.keys(value).length;
    if (new TextEncoder().encode(raw).length <= 4096) {
      if ((value.op === "create" || value.op === "leave") && size === 1) return raw;
      if (typeof value.room === "string") {
        if (value.op === "join" && size === 2) return raw;
        if (value.op === "say" && size === 3 && typeof value.text === "string") return raw;
      }
    }
  } catch {
    // Caller data must not appear in exceptions.
  }
  throw new GuestError("invalid_input");
}

async function issue(port: number, signal: AbortSignal): Promise<string> {
  const response = await fetch(`http://127.0.0.1:${port}/v1/guest`, {
    method: "POST", signal, redirect: "error", credentials: "omit", cache: "no-store",
  });
  const ticket = await response.text();
  if (response.status === 429 && ticket === "ticket_limit") throw new GuestError("ticket_limit");
  if (response.status === 503 && ticket === "unavailable") throw new GuestError("unavailable");
  if (response.status !== 201 || !/^[0-9a-f]{32}$/.test(ticket)) throw new GuestError("invalid_response");
  return ticket;
}

export async function openGuest(port: number): Promise<Guest> {
  if (!Number.isInteger(port) || port < 1 || port > 65535) throw new GuestError("invalid_port");
  const signal = AbortSignal.timeout(6000);
  let connection: ReturnType<typeof upgrade>;
  try {
    connection = upgrade(port, await issue(port, signal));
  } catch (error) {
    if (error instanceof GuestError) throw error;
    throw new GuestError(signal.aborted ? "timeout" : "transport");
  }

  const socket = connection.socket;
  const queue: Packet[] = [];
  let active: string | undefined;
  let greeted = false;
  let failure: GuestError | undefined;
  let pending: { resolve(packet: Packet): void; reject(error: GuestError): void } | undefined;
  let closing: Promise<void> | undefined;

  function stop(code: Failure) {
    if (failure) return;
    failure = new GuestError(code);
    socket.onmessage = socket.onerror = socket.onclose = null;
    signal.removeEventListener("abort", timeout);
    queue.length = 0;
    pending?.reject(failure);
    pending = undefined;
    if (code !== "closed") connection.destroy();
  }
  function timeout() { stop("timeout"); }

  function read(): Promise<Packet> {
    if (failure) return Promise.reject(failure);
    if (pending) return Promise.reject(new GuestError("busy"));
    const packet = queue.shift();
    if (packet) return Promise.resolve(packet);
    return new Promise((resolve, reject) => { pending = { resolve, reject }; });
  }

  socket.onmessage = ({ data }) => {
    let packet: Packet;
    try {
      packet = decode(data);
    } catch {
      return stop("invalid_response");
    }
    if (greeted ? packet.event === "hello" : packet.event !== "hello") return stop("invalid_response");
    greeted = true;
    if (packet.event === "joined") active = packet.room;
    if (packet.event === "left") active = undefined;
    if (packet.event === "message" && packet.room !== active) return stop("invalid_response");
    if (pending) {
      pending.resolve(packet);
      pending = undefined;
    } else if (queue.length < 16) queue.push(packet);
    else stop("overflow");
  };
  socket.onerror = () => stop(connection.rejected() ? "invalid_ticket" : "transport");
  socket.onclose = ({ code }) => stop(code === 4001 ? "session_expired" : "transport");
  signal.addEventListener("abort", timeout, { once: true });
  if (signal.aborted) timeout();
  const hello = await read();
  signal.removeEventListener("abort", timeout);
  if (hello.event !== "hello") throw new GuestError("invalid_response");

  return {
    id: hello.id,
    send(command) {
      if (failure) throw failure;
      const body = encode(command);
      if (socket.bufferedAmount + new TextEncoder().encode(body).length > 64 * 1024) {
        throw new GuestError("overflow");
      }
      if (socket.readyState !== WebSocket.OPEN) throw new GuestError("transport");
      try {
        socket.send(body);
      } catch {
        stop("transport");
        throw failure;
      }
    },
    next: () => read() as Promise<GuestEvent>,
    close() {
      if (closing) return closing;
      if (failure) return Promise.resolve();
      stop("closed");
      closing = new Promise<void>(resolve => {
        const timer = setTimeout(() => { connection.destroy(); finish(); }, 2000);
        function finish() {
          clearTimeout(timer);
          socket.onclose = null;
          resolve();
        }
        socket.onclose = finish;
        socket.close(1000);
      });
      return closing;
    },
  };
}
