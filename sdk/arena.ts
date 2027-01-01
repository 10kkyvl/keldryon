import { origin, type Endpoint } from "./index.ts";
import { RpcError, type Output } from "./index.ts";
import { arenaUpgrade } from "./upgrade.mjs";

export interface ArenaState {
  event: "state";
  match_id: number;
  ticks: number;
  positions: [number, number];
  terminal: boolean;
  winner_id: number | null;
  inputs?: number[];
}

export interface ActiveArenaState extends ArenaState {
  inputs: number[];
  mode: "turn" | "fixed";
  ready: boolean;
  epoch: number;
  seat: 0 | 1;
  accepted: [number, number];
  held: [boolean, boolean];
}

export interface Arena {
  next(): Promise<ArenaState>;
  send(run: boolean): void;
  close(): void;
}

export interface ActiveArena {
  next(): Promise<ActiveArenaState>;
  send(run: boolean, seq: number): void;
  close(): void;
}

const integer = (n: number, max: number) => Number.isSafeInteger(n) && n >= 0 && n <= max;
const id = (n: number) => Number.isSafeInteger(n) && n > 0;

function valid(s: ActiveArenaState, match: number, active: boolean, tick: number): boolean {
  if (s.event !== "state" || s.match_id !== match || !integer(s.ticks, 240)
    || !Array.isArray(s.positions) || s.positions.length !== 2
    || !s.positions.every(p => integer(p, Math.min(10, s.ticks)))) return false;
  const [a, b] = s.positions;
  const reached = a === 10 || b === 10;
  if (s.terminal !== (reached || active && s.mode === "fixed" && s.ticks === 240)
    || (reached && a !== b ? !id(s.winner_id!) : s.winner_id !== null)) return false;
  if (active || s.terminal) {
    if (!Array.isArray(s.inputs) || s.inputs.length !== s.ticks
      || !s.inputs.every(mask => integer(mask, 3))
      || s.inputs.reduce((p, mask) => p + (mask & 1), 0) !== a
      || s.inputs.reduce((p, mask) => p + (mask >> 1), 0) !== b) return false;
  }
  if (!active) return s.ticks === tick + 1 && Object.keys(s).length === (s.terminal ? 7 : 6);
  return Object.keys(s).length === 13 && s.ticks >= tick && id(s.epoch)
    && integer(s.seat, 1) && (s.mode === "fixed" || s.mode === "turn")
    && typeof s.ready === "boolean" && Array.isArray(s.accepted) && s.accepted.length === 2
    && s.accepted.every(seq => integer(seq, 512)) && Array.isArray(s.held)
    && s.held.length === 2 && s.held.every(v => typeof v === "boolean");
}

/** Resolve only the logical name in this player's arena.ticket response. */
export function openArena(match: number, seat: Output<"arena.ticket">,
  ports: ReadonlyMap<string, Endpoint>, signal?: AbortSignal): Promise<Arena> {
  const port = ports.get(seat.server);
  if (port === undefined) return Promise.reject(new RpcError(0, "unknown_server"));
  if ([...ports.values()].some(value => typeof value !== typeof port)) return Promise.reject(new RpcError(0, "invalid_input"));
  return connect(port, seat.ticket, match, false, signal);
}

/** Open or resume directly on a trusted API endpoint. No standalone ticket. */
export function openActiveArena(port: Endpoint, token: string, match: number,
  signal?: AbortSignal): Promise<ActiveArena> {
  return connect(port, token, match, true, signal);
}

async function connect(port: Endpoint, token: string, match: number, active: boolean, signal?: AbortSignal) {
  if (!id(match)) throw new RpcError(0, "invalid_input");
  origin(port);
  const format = active ? /^[0-9a-f]{64}$/ : /^[0-9a-f]{32}$/;
  if (typeof token !== "string" || !format.test(token)) throw new RpcError(0, "invalid_credentials");
  if (signal?.aborted) throw new RpcError(0, "cancelled");
  const conn = arenaUpgrade(port, token, active ? match : undefined);
  const { socket } = conn;
  const queue: ActiveArenaState[] = [];
  let tick = -1;
  let failure: RpcError | undefined;
  let pending: { resolve(s: ActiveArenaState): void; reject(e: RpcError): void } | undefined;
  let rejectOpen: ((e: RpcError) => void) | undefined;
  const timer = setTimeout(() => stop("timeout"), 6000);
  const cancel = () => stop("cancelled");

  function stop(code: string, status = 0) {
    if (failure) return;
    failure = new RpcError(status, code);
    clearTimeout(timer);
    signal?.removeEventListener("abort", cancel);
    socket.onopen = socket.onmessage = socket.onerror = socket.onclose = null;
    conn.destroy();
    if (code !== "closed") queue.length = 0;
    pending?.reject(failure);
    pending = undefined;
    rejectOpen?.(failure);
  }

  await new Promise<void>((resolve, reject) => {
    rejectOpen = reject;
    signal?.addEventListener("abort", cancel, { once: true });
    socket.onopen = () => { clearTimeout(timer); rejectOpen = undefined; resolve(); };
    socket.onerror = socket.onclose = () => {
      const status = conn.status() ?? 0;
      const codes: Record<number, string> = {
        400: "invalid_input", 401: active ? "unauthorized" : "invalid_ticket",
        404: "not_found", 409: "conflict", 410: "expired", 429: "rate_limited", 503: "unavailable",
      };
      stop(codes[status] ?? "transport", status);
    };
    socket.onmessage = ({ data }) => {
      try {
        if (typeof data !== "string" || data.length > 8192) return stop("invalid_response");
        const state = JSON.parse(data);
        if (!valid(state, match, active, tick)) return stop("invalid_response");
        tick = state.ticks;
        if (pending) {
          pending.resolve(state);
          pending = undefined;
        } else if (queue.length < 32) queue.push(state);
        else return stop("overflow");
        if (state.terminal) stop("closed");
      } catch {
        stop("invalid_response");
      }
    };
  });
  return {
    async next(): Promise<ActiveArenaState> {
      const state = queue.shift();
      if (state) return state;
      if (failure) throw failure;
      if (pending) throw new RpcError(0, "busy");
      const timeout = setTimeout(() => stop("timeout"), 30000);
      try {
        return await new Promise((resolve, reject) => { pending = { resolve, reject }; });
      } finally {
        clearTimeout(timeout);
      }
    },
    send(run: boolean, seq?: number) {
      if (failure) throw failure;
      if (typeof run !== "boolean" || (active ? !seq || !integer(seq, 512) : seq !== undefined)) {
        throw new RpcError(0, "invalid_input");
      }
      if (socket.bufferedAmount > 65536 - 128) throw new RpcError(0, "overflow");
      try {
        socket.send(JSON.stringify({ run, seq }));
      } catch {
        stop("transport");
        throw failure;
      }
    },
    close() { queue.length = 0; stop("cancelled"); },
  };
}
