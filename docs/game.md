# Matchmaking and Twelve Sparks

Two players share a pile of 12 sparks. Take the last spark to win. On each
turn, take 1, 2 or 3 sparks, up to the number left. You cannot repeat the
previous player's take unless exactly one spark remains. For example,
`3, 2, 3, 2, 1, 1` is a legal game won by the second player.

Send JSON objects to `POST /v1/rpc/<operation>` with `Content-Type: application/json`
and an `Authorization: Bearer <access>` header from [login](auth.md). Use the
[exact request and response types](../api/game.json). All numbers are
integers. IDs range from 1 to 9007199254740991 and timestamps are Unix
milliseconds. Success returns HTTP 200.

## Find a game

1. Call `queue.join` with `{"region":"eu-1","turn_seconds":60,"max_win_gap":2}`.
   The region must match `[a-z][a-z0-9-]{0,15}` in full. It is a player-selected
   label. The service does not measure latency or select a remote host.
2. The first compatible waiting player moves first. Both accounts must be
   enabled, choose the same region and agree on 60 or 300 seconds per turn.
   A ticket must still be live when the match is created. If it expires while
   the server waits, the next eligible ticket in queue order gets priority.
   If none remains, the new player joins the queue.
   The absolute difference in server-recorded wins must fit **both** players'
   optional limits. A limit of 0 requires equal totals. The default is
   9007199254740991, the maximum accepted value.
3. When no compatible player is waiting, the response includes `state: queued`,
   a `queue_id`, the region, turn duration and a five-minute deadline.
   Call `queue.cancel` with `{"queue_id":7}` to remove your own live request.
   A stale, foreign, matched or already cancelled ticket returns
   `{"cancelled":false}`. Repeating cancellation cannot cancel a newer ticket.
4. Poll `match.current` with `{}` to recover your queue or match, including after
   a new login. It has the same shape as `queue.join`. Keep the match ID to
   look up terminal results. The server sends no push updates.

Each account has at most one live ticket or match. A pair goes directly into
`ready`. A two-member lobby can also create a ready check with `lobby.start`.
The lobby owner moves first and each turn lasts 60 seconds.
If the project has a concurrent match budget and all slots are occupied,
pairing through `queue.join` or starting a match through `lobby.start`
returns HTTP 429 `capacity_full`. Existing matches can continue playing.

| Current state | Fields with values in addition to `state` |
| --- | --- |
| `idle` | None |
| `queued` | `queue_id`, `region`, `turn_seconds`, `expires_at` |
| `ready`, `playing` | `match_id`, `turn_seconds`, `expires_at` |

Remaining fields are present with value `null`.

## Confirm and play

Only the two participants can use these operations. They all return the full
match snapshot.

| Operation | Example body | Behavior |
| --- | --- | --- |
| `match.get` | `{"match_id":9}` | Read the latest committed snapshot, including terminal states. |
| `match.ready` | `{"match_id":9,"accept":true}` | Both must accept within 30 seconds. Repeating one acceptance keeps the original deadline. A refusal during the check ends the match as `declined`. |
| `match.move` | `{"match_id":9,"version":0,"take":3}` | Supply the current move version and a legal take on your turn. The server increments the version and starts the next turn's clock. |

Example snapshot immediately after the second acceptance

```json
{
  "match_id": 9, "state": "playing",
  "first_id": 12, "second_id": 19, "first_ready": true, "second_ready": true,
  "turn_seconds": 60, "expires_at": 1800000000000,
  "turn_id": 12, "version": 0, "remaining": 12, "last_take": 0, "winner_id": null
}
```

The server derives `turn_id` from the two players and the move version (0–12).
It is null outside play. `last_take` starts at zero. Only a final legal move
sets `winner_id` and `state: finished`. The server commits that move and the
[reward](economy.md) together. A repeat cannot award again. After a lost
response, read the snapshot before deciding what to send next.

At or past a ready or move deadline the match is `expired`. Expired snapshots
retain the elapsed deadline. Finished and declined snapshots report a null
deadline. Declines and timeouts release both players without a reward or
automatic requeue. Disconnects, login and server restarts do not pause clocks.

## Route a write

When several processes share one PostgreSQL database, either participant can
call `match.route` with `{"match_id":9}` on any of them. An example before
the first acceptance is

```json
{"node":"2fe8e1238f5a414085f42cf470645a9c","owner":null,"epoch":0,"expires_at":null}
```

`node` identifies the responding process. Each process starts with a fresh
random ID of 32 lowercase hexadecimal characters. A live lease names that
process in `owner` on its own endpoint and reports the same owner on every
other endpoint. Only the owner can accept `match.ready` or `match.move`.
The service does not forward requests. On `not_owner`, check the route again
and use the endpoint whose `node` matches `owner`, or wait for expiry.
Read `match.get` before retrying a move. Send only the normal request fields.

On a project without registered workers, the first successful ready check or move acquires a two-second lease.
Each successful write renews it using the database clock. Failed requests,
reads, matchmaking and lobby operations never acquire or renew a lease.
`expires_at` here is the lease deadline in Unix milliseconds, independent of
the ready and turn deadlines. Even a terminal move can leave a short lease.
After release or expiry, `owner` and `expires_at` are null and any process can
handle the next legal write. A graceful stop tries to release all leases held
by that process. A crash or failed release leaves them to expire.

`epoch` counts acquisitions for this match, starting at zero. A renewal
keeps the same epoch. A new acquisition increments it even when the same
process resumes after expiry. The move version changes only on a legal move.

## Errors and limits

Failures return an object such as `{"error":"conflict"}`.

| HTTP | Code | Meaning |
| --- | --- | --- |
| 400 | `invalid_input` | Missing, extra or mistyped fields, invalid IDs, region, pace, gap, version or take outside 1–3 |
| 401 | `unauthorized` | Missing, expired or invalid player session |
| 404 | `not_found` | Unknown operation, unknown match or caller outside the pair |
| 409 | `conflict` | Busy player, closed check, expired match, wrong turn, stale version, repeated take, too few sparks or transaction conflict |
| 409 | `not_owner` | Another process holds the lease, or the owner, epoch or deadline check failed during the write |
| 429 | `queue_full` | All 512 waiting slots are occupied and no compatible ticket was available |
| 429 | `capacity_full` | The configured concurrent match budget has no free slots |
| 503 | `database_disabled` / `unavailable` | Persistent API disabled or storage unavailable |

## Storage and recovery

[Migration 0005](../migrations/0005_game.sql) stores matches and
[migration 0009](../migrations/0009_lease.sql) adds one lease row per match
on first acquisition. Stop all older writers before migrating. One PostgreSQL
transaction lock orders matchmaking, lobby challenges and game writes across
all processes. Reads use committed snapshots. This limits write throughput.
The transaction holds the lease row lock through commit and rechecks owner,
epoch and database time after the move and any reward. A failed check rolls
back the entire write. If a suspended process leaves a transaction idle,
PostgreSQL disconnects that session after one second and releases its locks.
Check the committed version after a lost response or a 503. Keep the database
clock synchronized across restarts.

A ticket stores the account ID, preferences, win count and expiry. Matching or
cancellation removes it. The next successful admission also clears expired and
disabled tickets. Match rows retain both IDs, readiness, deadline, turn
duration, move version, remaining pile, last take and outcome without automatic
deletion. There is no full move log. Back up and restore the match state,
identity sequences and ledger together. The project backup tool excludes lease
rows. A restored match starts unowned at epoch zero with the saved move version.
Stop all previous writers before switching databases. To roll back, stop writes
and restore the pre-migration database with its corresponding server.

## Choosing rules

The default `sparks` rules also apply to old games and lobby challenges. Both players can select a different handler by adding `"ruleset":"stride"` to `queue.join`. The queue pairs only matching rulesets. Stride allows a take of 1 or 3, including repeated values, without overshooting zero. For example, four consecutive takes of 3 give the second player the win. An unknown string or a non-string selection gives 400. A well-formed but illegal take gives 409.

The server stores the selection on creation. Participants can inspect it through `match.rules` with a match ID. Keep the selected name locally while waiting. Existing v1 queue and match responses retain their original fields. Win counts and rankings span both modes. The [second game scenario](../tools/scenarios/extensions.py) checks mixed queues, denied actions, restart and a racing last move.

## Placement and separate game servers

When [regional placement](cluster.md) is enabled, queue and lobby creation reserve a seat on a fresh worker in the requested region. An unavailable region returns 503 `region_unavailable`, a full node pool or project returns 429 `capacity_full`. Existing queue tickets survive these failures. Drain stops new assignments while current games can finish. The route reflects worker liveness in this mode. Each mutation also checks its two-second write lease.

A queued player can select `"ruleset":"arena"` to enter the [dedicated race](dispatch.md). The ordinary ready check precedes the worker allocation. During the race there is no counter turn. Use `match.revision` with the match ID to read the [pinned revision](upgrade.md#change-the-rules-for-future-games) of any game you participate in.
