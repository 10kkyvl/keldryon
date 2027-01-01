import { origin, type Endpoint } from "./index.ts";
// Node 26 with a local port or trusted HTTPS origin. Never put a ticket in a URL or an error.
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
  | "invalid_input" | "busy" | "overflow"
  | "invalid_resume" | "invalid_cursor" | "still_connected" | "queue_full" | "rate_limited";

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
export type RecoverableCommand = Exclude<GuestCommand, { op: "say" }>
  | { op: "say"; room: string; text: string; seq: number };
export type RecoverableEvent =
  | { event: "joined"; room: string; cursor: number; next: number }
  | { event: "left" }
  | { event: "message"; room: string; from: number; text: string; cursor: number; seq: number }
  | { event: "error"; code: (typeof rejections)[number] | "invalid_sequence" };

export interface RecoverableGuest {
  readonly id: number;
  /** Last event returned by next(). A gap advances this to the server head. */
  readonly cursor: number;
  /** Next command sequence known to the server, refreshed on resume and own echo. */
  readonly nextSequence: number;
  /** A true result requires a full state refresh from the game. */
  readonly gap: boolean;
  send(command: RecoverableCommand): void;
  next(): Promise<RecoverableEvent>;
  /** After close or a transport loss. The new socket owns the seat. */
  resume(): Promise<RecoverableGuest>;
  close(): Promise<void>;
}

type Seat = { id: number; room: string; resume: string; cursor: number };
type Resumed = Seat & { event: "resumed"; gap: boolean; next: number };
type Joined = Omit<Seat, "id"> & { event: "joined"; next: number };
type Packet = GuestEvent | Hello | Resumed | Joined | RecoverableEvent;
const hex = (v: unknown) => typeof v === "string" && /^[0-9a-f]{32}$/.test(v);
const offset = (v: unknown) => typeof v === "number" && Number.isSafeInteger(v) && v >= 0;
const validId = (value: unknown) =>
  typeof value === "number" && Number.isSafeInteger(value) && value > 0;

function decode(raw: unknown, v2: boolean): Packet {
  if (typeof raw === "string" && raw.length <= 8192) {
    const value = JSON.parse(raw);
    const size = Object.keys(value).length;
    const room = hex(value.room);
    if (v2) {
      const seat = room && hex(value.resume) && offset(value.cursor) && validId(value.next);
      if (value.event === "resumed" && size === 7 && seat && validId(value.id)
        && typeof value.gap === "boolean") return value;
      if (value.event === "joined" && size === 5 && seat && value.next === 1) return value;
      if (value.event === "message" && size === 6 && room && validId(value.from)
        && validId(value.cursor) && validId(value.seq) && typeof value.text === "string"
        && value.text.length && new TextEncoder().encode(value.text).length <= 1024) return value;
      if (value.event === "error" && size === 2 && value.code === "invalid_sequence") return value;
    }
    switch (value.event) {
      case "hello": if (size === 2 && validId(value.id)) return value; break;
      case "joined": if (!v2 && size === 2 && room) return value; break;
      case "left": if (size === 1) return value; break;
      case "message":
        if (!v2 && size === 4 && room && validId(value.from) && typeof value.text === "string") return value;
        break;
      case "error": if (size === 2 && rejections.includes(value.code)) return value; break;
    }
  }
  throw new GuestError("invalid_response");
}

function encode(command: GuestCommand | RecoverableCommand, v2: boolean): string {
  try {
    const raw = JSON.stringify(command);
    const value = JSON.parse(raw);
    const size = Object.keys(value).length;
    if (new TextEncoder().encode(raw).length <= 4096) {
      if ((value.op === "create" || value.op === "leave") && size === 1) return raw;
      if (typeof value.room === "string") {
        if (value.op === "join" && size === 2) return raw;
        if (value.op === "say" && typeof value.text === "string"
          && (v2 ? size === 4 && validId(value.seq) : size === 3)) return raw;
      }
    }
  } catch {
    // Caller data must not appear in exceptions.
  }
  throw new GuestError("invalid_input");
}

async function issue(port: Endpoint, signal: AbortSignal): Promise<string> {
  const response = await fetch(`${origin(port)}/v1/guest`, {
    method: "POST", signal, redirect: "error", credentials: "omit", cache: "no-store",
  });
  const ticket = await response.text();
  if (response.status === 429 && ticket === "rate_limited") throw new GuestError("rate_limited");
  if (response.status === 429 && ticket === "ticket_limit") throw new GuestError("ticket_limit");
  if (response.status === 503 && ticket === "unavailable") throw new GuestError("unavailable");
  if (response.status !== 201 || !/^[0-9a-f]{32}$/.test(ticket)) throw new GuestError("invalid_response");
  return ticket;
}

export async function openGuest(port: Endpoint): Promise<Guest> {
  const stream = await connect(port, false);
  return { id: stream.id, send: stream.send, close: stream.close,
    next: () => stream.read() as Promise<GuestEvent> };
}

export function openRecoverableGuest(port: Endpoint): Promise<RecoverableGuest> {
  return recoverable(port);
}

async function recoverable(port: Endpoint, prior?: Seat): Promise<RecoverableGuest> {
  const stream = await connect(port, true, prior);
  const resumed = stream.resumed;
  let seat: Seat | undefined = resumed && {
    id: resumed.id, room: resumed.room, resume: resumed.resume,
    cursor: resumed.gap ? resumed.cursor : prior!.cursor,
  };
  let next = resumed?.next ?? 1;
  let gap = resumed?.gap ?? false;
  let restoring = false;
  return {
    id: stream.id,
    get gap() { return gap; },
    get cursor() { return seat?.cursor ?? 0; },
    get nextSequence() { return next; },
    send: stream.send,
    async next() {
      const packet = await stream.read();
      if (packet.event === "joined" && "resume" in packet) {
        seat = { id: stream.id, room: packet.room, resume: packet.resume, cursor: packet.cursor };
        next = packet.next;
        gap = false;
        return { event: "joined", room: seat.room, cursor: seat.cursor, next };
      }
      if (packet.event === "left") {
        seat = undefined;
        gap = false;
        next = 1;
        return packet;
      }
      if (packet.event === "error") return packet;
      if (packet.event === "message" && "cursor" in packet && seat &&
        packet.room === seat.room && packet.cursor === seat.cursor + 1) {
        // A packet buffered in the socket has not necessarily reached the application.
        seat.cursor = packet.cursor;
        if (packet.from === stream.id) next = Math.max(next, packet.seq + 1);
        return packet;
      }
      await stream.close();
      throw new GuestError("invalid_response");
    },
    async resume() {
      if (!seat) throw new GuestError("invalid_resume");
      if (restoring || !stream.stopped()) throw new GuestError("busy");
      restoring = true;
      try {
        const replacement = await recoverable(port, { ...seat });
        seat = undefined;
        return replacement;
      } finally {
        restoring = false;
      }
    },
    close: stream.close,
  };
}

async function connect(port: Endpoint, v2: boolean, prior?: Seat) {
  try { origin(port); } catch { throw new GuestError("invalid_port"); }
  const signal = AbortSignal.timeout(6000);
  let connection: ReturnType<typeof upgrade>;
  try {
    connection = upgrade(port, prior?.resume ?? await issue(port, signal), v2 ? 2 : 1, prior?.cursor);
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
      packet = decode(data, v2);
    } catch {
      return stop("invalid_response");
    }
    if (greeted ? packet.event === "hello" || packet.event === "resumed"
      : packet.event !== (prior ? "resumed" : "hello")) return stop("invalid_response");
    if (packet.event === "resumed") {
      if (!prior || packet.id !== prior.id || packet.room !== prior.room
        || packet.cursor < prior.cursor || packet.resume === prior.resume) return stop("invalid_response");
      active = packet.room;
    }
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
  socket.onerror = () => {
    const status = connection.status();
    if (status === 429) return stop("rate_limited");
    if (status === 401) return stop(prior ? "invalid_resume" : "invalid_ticket");
    if (prior && status === 409) return stop("still_connected");
    if (prior && status === 400) return stop("invalid_cursor");
    stop(status === 503 ? "unavailable" : "transport");
  };
  socket.onclose = ({ code }) => stop(code === 4001 ? "session_expired"
    : v2 && code === 4002 ? "queue_full" : "transport");
  signal.addEventListener("abort", timeout, { once: true });
  if (signal.aborted) timeout();
  const hello = await read();
  signal.removeEventListener("abort", timeout);
  if (hello.event !== "hello" && hello.event !== "resumed") throw new GuestError("invalid_response");

  return {
    id: hello.id,
    resumed: hello.event === "resumed" ? hello : undefined,
    stopped: () => !!failure,
    send(command: GuestCommand | RecoverableCommand) {
      if (failure) throw failure;
      const body = encode(command, v2);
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
    read,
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
