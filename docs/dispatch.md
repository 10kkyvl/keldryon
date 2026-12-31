# Assign a game to a local studio server

Use the [RPC contracts](../api/dispatch.json), [two-seat worker](arena.md) and a trusted dispatcher. One dispatcher controls one assignment. It can supply a worker that is already waiting for its stdin setup line. Keldryon never accepts an executable or opens a connection to a player-supplied address. The example runs on one trusted development host with synthetic players. Start with a disposable database and [PostgreSQL 16](../CONTRIBUTING.md).

```sh
cargo build --locked
python3 -B tools/match_cost.py
```

The [integration example](../tools/scenarios/dispatch.py) runs the actual worker and two WebSocket clients. The dispatcher and both clients share a test harness. A studio should keep these responsibilities separate.

## Form a pair

1. Two signed-in players call `queue.join` with matching settings, for example `{"region":"test","turn_seconds":60,"ruleset":"arena"}`. Use the 60 or 300 compatibility value for pairing. The worker has its own clock.
2. Read `match.current` to recover the match ID and `match.route` for the owning node. Both players call `match.ready` there as in the [counter game](game.md). A declined check releases the slot. Once both accept, the state becomes `playing` and a **ten-second** allocation window starts. Polling leaves that deadline unchanged. `turn_id` is null and `match.move` gives 409. Read the rules revision with `match.revision`.
3. The dispatcher calls `admin.allocate` on the owner with the installation owner credential, the match ID and a logical server name such as `local`. Names use the same syntax as [regions](cluster.md). The owner credential carries full installation rights and stays with the dispatcher. One transaction returns two seat IDs, their respective tickets, the match ID and an `arena_` server token scoped to this game. A second allocation returns 409. On a lost allocation response let the window expire and pair again.
4. Supply only the five [setup fields](arena.md) to the waiting process. Read its ready event and store its loopback port against the logical name in a trusted local map. Use the **server token** on `server.started` with the match ID to acknowledge readiness. This opens a **25-second** game window once. A replay while playing does not extend it. A missing or late acknowledgment leaves the game expired and frees its slot.
5. Each participant calls `arena.ticket` with their own session and the match ID. It returns their own ticket and logical server name for up to ten seconds from allocation. A retry returns the same ticket. Resolve only names in the trusted map. The worker admits one connection per seat and stops waiting ten seconds after startup. Both deadlines apply. Unknown seats and closed ticket windows give 404.

## Record a result

On the worker's `result` event, remove the event name and submit the remaining fields to `server.result` with the server token. The owner validates membership, the active deadline and the lease epoch. The report contains `match_id`, `winner_id`, `ticks` (1–240) and `simulation_ns` (0–12 billion). A stopped or drawn race supplies no result. Its database reservation expires on its deadline. The local worker is trusted to decide the outcome and measure its work. The host does not replay arbitrary game logic.

A successful report returns `recorded: true`. The transaction stores a single result, ends the reservation, credits ten coins and one leaderboard point and grants the winner's first-win item if eligible. The version and last take stay zero because there were no counter moves. The worker's ticks are separate. Matching retries return `recorded: false` for up to one hour after allocation. Changed reports give 409. An invalid or unrelated server token gives 401. Use `match.get` for the durable outcome if a reply is lost or a backup has been restored.

A durable assignment marker prevents a second allocation even if pending tickets disappear. Ticket fields clear on settlement. Every API process also attempts a bounded cleanup once per second, clearing expired tickets and removing dispatch rows older than one hour in batches of up to 128. Checks at read time enforce the actual deadlines during a backlog or outage.

An expired or replaced owner cannot commit. A dispatcher receives 409 `not_owner` on a stale process and should consult its trusted routing map. A clean restart of the API on the same database preserves valid dispatches. An unclean database restart or backup restore may discard them. Stop any orphan worker, let the reservation expire and start a new match. There is no mid-race transfer of simulation state.
