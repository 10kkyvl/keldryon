import { type Endpoint } from "./index.ts";
// The route response selects a key, never an address.
import { playerClient, RpcError, type Input, type Output } from "./index.ts";

export interface RoutedMove {
  snapshot: Output<"match.get">;
  // A changed version is authoritative but does not prove which request won.
  source: "reply" | "snapshot";
}

export async function routedMove(
  nodes: ReadonlyMap<string, Endpoint>, entry: string, token: string,
  move: Input<"match.move">, timeoutMs = 6000,
): Promise<RoutedMove> {
  if (!Number.isSafeInteger(timeoutMs) || timeoutMs < 1 || timeoutMs > 15000
    || nodes.size === 0 || nodes.size > 128) throw new RpcError(0, "invalid_input");
  const deadline = AbortSignal.timeout(timeoutMs);
  const trusted = new Map(nodes);
  const remote = typeof trusted.get(entry) === "string";
  if (!trusted.has(entry)) throw new RpcError(0, "unknown_node");
  if ([...trusted.values()].some(value => (typeof value === "string") !== remote)) {
    throw new RpcError(0, "invalid_input");
  }
  const command = { ...move };
  const key = { match_id: command.match_id };
  const clients = new Map([...trusted].map(([id, port]) =>
    [id, playerClient(port, token, deadline)] as const));
  let node = entry;
  let uncertain = false;
  let retried = false;
  const visited = new Set<string>();
  const failed = new Set<string>();
  for (let hop = 0; hop < 6; hop++) {
    if (deadline.aborted) throw new RpcError(0, "timeout");
    const client = clients.get(node);
    if (!client) throw new RpcError(0, "unknown_node");
    if (visited.has(node)) throw new RpcError(0, "route_loop");
    visited.add(node);
    let writing = false;
    try {
      if (uncertain) {
        const snapshot = await client.call("match.get", key);
        if (snapshot.match_id !== key.match_id) throw new RpcError(0, "invalid_response");
        if (snapshot.version !== command.version || snapshot.state !== "playing") {
          return { snapshot, source: "snapshot" };
        }
        uncertain = false;
        if (remote || retried) throw new RpcError(0, "outcome_unknown");
        retried = true;
      }
      const route = await client.call("match.route", key);
      if (route.node !== node) throw new RpcError(0, "unknown_node");
      if (route.owner !== null && route.owner !== node) {
        node = route.owner;
        continue;
      }
      writing = true;
      const snapshot = await client.call("match.move", command);
      if (snapshot.match_id !== key.match_id || snapshot.version !== command.version + 1) {
        throw new RpcError(0, "invalid_response");
      }
      return { snapshot, source: "reply" };
    } catch (error) {
      if (!(error instanceof RpcError)) throw error;
      if (deadline.aborted) throw new RpcError(0, "timeout");
      if (writing && error.code === "not_owner") {
        // A retired generation can still read an unowned match. Its rejected
        // write never committed. Let an eligible peer attempt the claim.
        failed.add(node);
        const next = [...trusted.keys()].find(id => !failed.has(id));
        if (!next) throw error;
        node = next;
        visited.clear();
        continue;
      }
      if (writing && retried && error.code === "conflict") {
        // The version might have advanced since the recovery read.
        uncertain = true;
        visited.clear();
        continue;
      }
      if (!["transport", "timeout", "unavailable"].includes(error.code)) throw error;
      if (remote && !writing) throw error;
      uncertain ||= writing;
      failed.add(node);
      const next = [...trusted.keys()].find(id => !failed.has(id));
      if (!next && !writing) throw error;
      node = next ?? node;
      visited.clear();
    }
  }
  throw new RpcError(0, "route_limit");
}
