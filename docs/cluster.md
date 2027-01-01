# Regional match placement and draining

For a networked game, configure [HTTPS, WSS and trusted node addresses](gateway.md). Numeric port examples run on loopback.

A project can assign each two-player match to a local worker when the pair forms. All workers use the same writable PostgreSQL database. A region is a configured label. The listener remains on loopback and the service never measures network distance.

## Enable a worker

Apply [migration 0016](../migrations/0016_cluster.sql) with the rest of the migrations. Start the server with the existing database configuration and all three settings together.

```sh
KELDRYON_NODE_NAME=blue KELDRYON_NODE_REGION=eu-1 KELDRYON_NODE_SLOTS=4 \
  KELDRYON_PORT=0 cargo run --locked
```

- Use a distinct logical name for each worker. Names start with a lowercase ASCII letter and contain lowercase letters, digits and hyphens, up to 32 characters. Regions follow the same rules with a 16-character limit.
- Set 1–10000 simultaneous matches per worker. Each database holds up to 128 names, including offline workers. Reuse a name to restart the same logical worker. Only a replacement that binds its listener successfully can register. It takes over the name immediately, increments its generation and receives a fresh random routing ID. A drain survives replacement.
- Omit all three settings on a fresh project to keep the original [two-second match leases](failover.md). Registration enables placement for the entire database. Even if all workers stop, the service keeps the registry and refuses to allocate to an absent region. A process without settings can serve reads and forward a pairing request to the shared database. It cannot take ownership in a registered project.

A worker refreshes its registration every 500 ms. PostgreSQL time at or past the three-second expiry makes the worker unavailable. An expired or replaced process cannot refresh its row or regain capacity. Its `/readyz` reports 503. Restart it with the same logical name. A clean shutdown attempts immediate release. An outage can delay release until expiry.

## Pair and play

`queue.join` uses the ticket region. A lobby owner can send `{"lobby_id":7,"region":"eu-1"}` to `lobby.start`. Omission selects the receiving worker's region. Supply a region if that process has no registration. Explicit null is invalid.

Both paths use the same game lock. A single database statement checks the ticket or both lobby heartbeats, the [project budget](budget.md), worker availability and free slots. It picks the accepting worker with the most free slots in that region, breaking ties by name. The match, rules and owner commit together. Each live ready check or game occupies one slot. Decline, expiry or finish frees it immediately, even without a cleanup request.

| Outcome | What to do |
| --- | --- |
| 503 `region_unavailable` | No live worker accepts that region, or the default region is unavailable. Wait for a worker or explicitly select another region. |
| 429 `capacity_full` | The project or region has reached capacity. Retry pairing after a slot opens. An unmatched ticket can still wait in a full region. |
| 409 `not_owner` | Consult `match.route` again and read the latest version before submitting another write. |

A refusal leaves the waiting ticket intact and creates no reservation or charge. A player can cancel their own ticket and choose another region. There is no automatic cross-region fallback.

Participants see the assigned opaque owner and epoch 1 via `match.route` immediately. Registered ownership follows the worker heartbeat between turns. The reported expiry is the current registration deadline in Unix milliseconds. A terminal match has no route owner. The response contains no host address or logical worker name.

After expiry or shutdown the route owner becomes null. A successful ready check or move on a live, accepting worker with a free slot in the same region takes over and increments the epoch. A game created before registration can acquire its first regional assignment on a successful claim. The original turn deadline and version still apply. The server rechecks the worker, epoch and two-second write lease after the mutation and any reward. Failure rolls back the whole request. Recovery requires a client retry while the match is live.

## Stop taking new games

Use the process owner's bearer credential with the [registry operations](../api/cluster.json). Player and delegated staff tokens cannot change or inspect the registry.

1. Send `{}` to `admin.nodes`. Find the name and current generation. Each row shows configured slots, active matches, free slots for new work, liveness and expiry.
2. Send `{"name":"blue","generation":1,"seconds":60}` to `admin.drain`. A positive timer of up to 86400 seconds immediately blocks new assignments and takeovers on this worker. Existing games keep their owner. A healthy draining worker continues to report HTTP 200 on `/readyz`.
3. Poll `admin.nodes`. Repeating the drain preserves its original `drain_until` in Unix milliseconds. At the deadline `overdue` becomes true if matches remain. Players can finish normally. Stop the worker once `active` reaches zero.
4. Send the same name and current generation with `seconds` set to 0 to resume. Repeating resume is safe. An absent name or stale generation returns 409 `conflict`. Read the registry again before acting on a replacement.

## Recovery and checks

The [backup](operations.md) excludes worker rows and match leases. Configure workers again on the restored database before opening it to players. To roll back the schema, stop all writers and restore a pre-upgrade snapshot with its matching binary.

After `cargo build --locked`, run `python3 -B tools/cluster.py` with the [PostgreSQL 16 tools](../CONTRIBUTING.md). It runs local processes and a disposable database, races the two entry paths, suspends a worker, starts a replacement and checks committed rewards. It also simulates expiry during a real account lock wait and during an award. These checks cover one database and local workers. They do not measure regional latency or database failover.
