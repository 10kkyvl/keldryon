# Assign a game to a local studio server

Use the [RPC contracts](../api/dispatch.json), [two-seat worker](arena.md) and a trusted dispatcher. One dispatcher controls one assignment. It can supply a worker that is already waiting for its stdin setup line. Keldryon never accepts an executable or opens a connection to a player-supplied address. The example runs on one trusted development host with synthetic players. Start with a disposable database and [PostgreSQL 16](../CONTRIBUTING.md).

```sh
cargo build --locked
cargo xtask match-cost
```

The [integration example](../xtask/src/clients/arena/dispatch.rs) runs the actual worker and two WebSocket clients. The dispatcher and both clients share a test harness. A studio should keep these responsibilities separate.

Before launch, the project owner calls `admin.grant` with `{"role":"dispatcher"}`.
Pass only the returned token to the dispatcher as its bearer for `admin.allocate`,
`admin.assign` and `admin.assignment`. The [two-project drill](../xtask/src/database/incidents.rs)
runs assignment, studio sign-in and independent rotation with synthetic players.

## Form a pair

1. Two signed-in players call `queue.join` with matching settings, for example `{"region":"test","turn_seconds":60,"ruleset":"arena"}`. Use the 60 or 300 compatibility value for pairing. The worker has its own clock.
2. Read `match.current` to recover the match ID and `match.route` for the owning node. Both players call `match.ready` there as in the [counter game](game.md). A declined check releases the slot. Once both accept, the state becomes `playing` and a **ten-second** allocation window starts. Polling leaves that deadline unchanged. `turn_id` is null and `match.move` gives 409. Read the rules revision with `match.revision`.
3. The dispatcher calls `admin.allocate` on the owning node with its dispatcher token, the match ID and a logical server name such as `local`. Names use the same syntax as [regions](cluster.md). One transaction returns two seat IDs, their respective tickets, the match ID and an `arena_` server token scoped to this game. A second allocation returns 409. If the reply is lost, inspect the assignment and cancel a pending launch. Use `admin.assign` for recoverable tickets.
4. Supply only the five [setup fields](arena.md) to the waiting process. Read its ready event and store its loopback port against the logical name in a trusted local map. Use the **server token** on `server.started` with the match ID to acknowledge readiness. This opens a **25-second** game window once. A replay while playing does not extend it. A missing or late acknowledgment leaves the game expired and frees its slot.
5. Each participant calls `arena.ticket` with their own session and the match ID. It returns their own ticket and logical server name for up to ten seconds from allocation. A retry returns the same ticket. Resolve only names in the trusted map. The worker admits one connection per seat and stops waiting ten seconds after startup. Both deadlines apply. An unknown seat gives 404 `not_found`. A participant in a running race receives 404 `ticket_expired` after the ticket window closes.

## Record a result

On the worker's `result` event, remove the event name and submit the remaining fields to `server.result` with the server token. The owner validates membership, the active deadline and the lease epoch. The report contains `match_id`, `winner_id`, `ticks` (1–240) and `simulation_ns` (0–12 billion). A stopped or drawn race supplies no result. Its database reservation expires on its deadline. The local worker is trusted to decide the outcome and measure its work. The host does not replay arbitrary game logic.

A successful report returns `recorded: true`. The transaction stores a single result, ends the reservation, credits ten coins and one leaderboard point and grants the winner's first-win item if eligible. The version and last take stay zero because there were no counter moves. The worker's ticks are separate. Matching retries return `recorded: false` for up to one hour after allocation. Changed reports give 409. An invalid or unrelated server token gives 401. Use `match.get` for the durable outcome if a reply is lost or a backup has been restored.

A durable assignment marker prevents a second allocation even if pending tickets disappear. Ticket fields clear on settlement. Every API process also attempts a bounded cleanup once per second, clearing expired tickets and removing dispatch rows older than one hour in batches of up to 128. Checks at read time enforce the actual deadlines during a backlog or outage.

An expired or replaced owner cannot commit. A dispatcher receives 409 `not_owner` on a stale process and should consult its trusted routing map. A clean restart of the API on the same database preserves valid dispatches. An unclean database restart or backup restore may discard them. Stop any orphan worker, let the reservation expire and start a new match. There is no mid-race transfer of simulation state.

## Recover an uncertain launch

Before starting a worker, store its match ID, logical server and a fresh `server_token` in private dispatcher storage. Generate it as `arena_` followed by 32 random bytes encoded as 64 lowercase hex digits. Never reuse one across matches. Keep the dispatcher token out of the worker. Revoking the dispatcher grant leaves already issued server tokens valid until their own deadlines.

1. Call `admin.assign` with those three fields on the owner. Use the returned match ID, two player IDs and two tickets for the startup line. This API stores only the token digest. A new reservation returns `created: true`.
2. If the reply is missing, call `admin.assignment` with `{"match_id":31,"server":"local","action":"inspect"}`. Substitute the real ID. The reply contains `state`, `expires_at` in Unix milliseconds or null, and `winner_id` or null. An available game has no assignment yet. For `pending`, retry the same `admin.assign` before the original deadline. It returns the original tickets with `created: false`. Any changed server or token gives 409.
3. Serialize worker launches by match ID in the dispatcher. Check whether the process is already running before starting one. A repeated receipt grants no additional start. If launch fails, set `action` to `cancel`. A successful cancellation returns `cancelled`, clears the tickets, expires the match and releases capacity once. Cancel and start are mutually exclusive. Cancellation can be repeated while the dispatch record exists.
4. For `started`, use the running worker. For `finished`, read the result. If the state is `expired` or `unavailable`, do not start a new worker for that ID. An unavailable record could belong to API-hosted Arena or a lost temporary dispatch. Check the original game mode and deadline.

The legacy `admin.allocate` allows inspection and cancellation but cannot recover its original token. A matching terminal report can still be retried during the one-hour retention window. Run `cargo xtask assignment` to interrupt the database link before the write and after commit, then restart the dispatcher and race a cancellation against a start.
