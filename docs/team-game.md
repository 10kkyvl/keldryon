# Play a two-on-two match

Four players join as two [parties](party.md). Each player accepts a seat, sees the same board and can recover the match after reconnecting. In the built-in Relay game, the first team to reach four points wins. Both winners earn ten coins and one leaderboard point each.

## Find an opponent

Use the [persistent API](api.md) with a separate [player session](auth.md) for each account. Send JSON to `POST /v1/rpc/<operation>` with the player's bearer token. The [team contract](../api/team.json) lists the exact fields.

1. Each leader creates a party with `{"capacity":2}`, invites a friend and waits for that friend to accept. Each player reads `party.get` and confirms the current roster with `party.confirm`, for example `{"party_id":7,"revision":2,"ready":true}`.
2. Once both members have confirmed, each leader calls `team.join` with their own party ID and revision and a common region, for example `{"party_id":7,"revision":2,"region":"east"}`. On 409, read `party.get` again and check that nobody is already queued or playing. A player can have only one active ticket or match across team games, duels and Arena.
3. The first party sees `queued` and a `queue_id`. The next compatible party triggers a ready check. Each player polls `team.current` with `{}`. Save the `match_id` when the state becomes `ready`. All deadlines in team responses are Unix milliseconds.
4. Read `team.get` with `{"match_id":12}`, substituting the returned ID. Inspect `region`, `ruleset`, `revision` and `seats`. The first party is team 1, the next team 2. Players appear in party join order within each side. Your index is the position of your account ID in the array, starting at zero.
5. Each player sends `team.ready` with `{"match_id":12,"accept":true,"region":"east"}` within 30 seconds of pairing. The final acceptance creates the board at version 0 and changes the state to `playing`. With [regional workers](cluster.md), use `match.route` to find the owner before accepting or moving.

The queue holds up to 512 party tickets for five minutes each. The oldest compatible ticket in the same region goes first. A ready check takes one project slot and one regional slot when placement is enabled. HTTP 429 `capacity_full` leaves the waiting ticket intact. On 503 `region_unavailable`, check that the region has an accepting worker.

Any member can call `team.cancel` with `{"queue_id":4}` while waiting. A stale ticket returns `cancelled:false`. After pairing, use `team.ready` with `accept:false` to decline. A change to the roster or withdrawal of a party confirmation also cancels a pending ticket or ready check. A declined or expired match releases everyone without a winner, rewards or a result in history. The party can stay together for another game.

## Match by latency and rating

For each player, time three authenticated `auth.me` requests with `{}` against the chosen regional endpoint. Use the median round trip, rounded up to whole milliseconds. Share the results with your leader. Each leader submits their party's slowest value, for example `{"party_id":7,"revision":2,"region":"east","latency_ms":41}`. This estimate includes HTTP and server processing. The server cannot verify a client's measurement.

- Supply an integer from 1 to 150 ms. An explicit `null` or an out-of-range value returns 400. Omit `latency_ms` to use the plain queue. The two queues never match each other.
- The measured queue chooses the oldest compatible ticket. Both parties must request the same region, game revision and team size. Their reported latencies may differ by at most 50 ms.
- The server uses each party's mean leaderboard points, including zero for new accounts. No rounding applies. The allowed difference is 2 points initially, then 4, 6, 8 and 10 after 30, 60, 90 and 120 seconds of waiting by the older party. Only the rating range widens.

New arrivals trigger matching. If both parties are already waiting, either leader can repeat the same measured `team.join` to check for newly eligible opponents. While the ticket remains live this preserves its position and deadline. A different region or latency, or a repeated plain join, returns 409. To change the request, cancel the ticket first. After expiry a new join starts a fresh wait. Use `team.current` to check status without starting a search.

Each player checks `region` in `team.get` and sends it with `accept:true`. Missing the field on a measured match returns 400. For a plain match it is optional. A different region returns 409 and leaves the seat unconfirmed. Anyone can decline with `{"match_id":12,"accept":false}`.

## Play Relay

The initial board is `{"scores":[0,0],"next":0}`. The two scores follow team order. Seat indices cycle through 0, 2, 1, 3. The indicated player sends one or two points with `team.move`. Each accepted move increments the version and starts a new 60-second turn unless the game is over.

| Seat | Request | Scores after the move |
| --- | --- | --- |
| 0 | `{"match_id":12,"version":0,"command":{"points":1}}` | 1–0 |
| 2 | `{"match_id":12,"version":1,"command":{"points":2}}` | 1–2 |
| 1 | `{"match_id":12,"version":2,"command":{"points":1}}` | 2–2 |
| 3 | `{"match_id":12,"version":3,"command":{"points":2}}` | 2–4 |

All four players now see `finished`, `winner_team:2`, version 4 and `next:null` in the board. A [custom game](custom-rules.md) can define a different board, command and victory condition, with two to four seats per side. The server pins the rules key, revision and roster for the match.

## Recover after a disconnect

Sign back into the same account and read `team.get`. Only participants can read the board. Party changes after play starts do not replace a seat or pause the clock. If the deadline passes, the match expires without a win.

After a lost reply, 409 `conflict` or 503 `unavailable`, inspect the saved version and outcome before retrying. An accepted move cannot run again at the old version. On 409 `not_owner`, check the route again. Use `team.current` for active games and `team.history` with `{}` for completed results, including losses. History returns the latest 20 results by descending match ID. Supply `limit` from 1 to 100 and the previous page's last match ID as exclusive `before`.

The final board, individual results and [rewards](economy.md) commit together. Each winner sees one entry for this match in `wallet.history`. A first win across all games also grants one `victory_pin` in `inventory.history`. Check the score with `leaderboard.me`.

## Verify locally

From the repository root with the [PostgreSQL 16 tools](../CONTRIBUTING.md) and Python 3.11+, run the [four-player check](../tools/team_game.py). It creates and removes a disposable database.

```sh
cargo build --locked
python3 -B tools/team_game.py
```

The test measures real `auth.me` round trips on loopback, then uses synthetic latencies, ratings and queue timestamps to check the limits. Expect `Loopback RTT, region consent, FIFO, rating limits and ticket retries OK` and `Four seats, cancellation, disconnect, lost reply, restart, awards and duel OK`. [Migration 0023](../migrations/0023_team_game.sql) changes the wallet key to the match and recipient pair. Back up before migrating. To roll back, stop writes and restore the previous database and matching server together. The backup utility omits waiting party tickets and keeps the independent match seats and board.
