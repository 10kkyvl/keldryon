# Match rewards and standings

Each authoritative win adds **10 coins and 1 point**. The server records the reward in the same database transaction as the result. A rollback cancels both. Players can read their own wallet and see the standings. There are no client commands for granting coins, setting scores or claiming victories.

## Player API

Send a JSON object to `POST /v1/rpc/<operation>` with `Content-Type: application/json` and an `Authorization: Bearer <access>` header. The session determines the caller. See the [exact request and response shapes](../api/economy.json).

| Operation | Example body | Success (HTTP 200) |
| --- | --- | --- |
| `wallet.get` | `{}` | `{"coins":20}` for two wins, zero coins for a new player |
| `wallet.history` | `{"limit":1}` | `{"items":[{"id":7,"match_id":3,"coins":10,"points":1,"created_at":"2026-01-01T10:00:00.000000Z"}]}` |
| `leaderboard.top` | `{"limit":1}` | `{"items":[{"rank":1,"account_id":4,"name":"iris","score":2}]}` |
| `leaderboard.me` | `{}` | `{"rank":1,"score":2}` or `{"rank":null,"score":0}` before the first win |

Both lists accept an optional integer `limit` from 1 to 100, default 20. An empty list returns `{"items":[]}`. All numbers are integers within the JavaScript safe range.

History includes only the caller's awards, ordered by decreasing ledger ID. To continue after entry 7, send `{"before":7}`. The optional cursor is an exclusive integer from 1 through 9007199254740991. IDs can have gaps. Each request sees committed data at query time. Refresh the first page to pick up concurrent awards. Timestamps are UTC.

Standings include enabled accounts with at least one win. Higher scores come first. Ties go to the smaller account ID. Rank starts at 1 and is global even when the top list is limited. Disabling an account removes it from the standings and shifts later ranks. Its ledger remains intact.

## Errors

Errors return a JSON object such as `{"error":"invalid_input"}`.

| HTTP | Code | Meaning |
| --- | --- | --- |
| 400 | `invalid_input` | Wrong types, nulls, extra fields including account selectors, or out-of-range values |
| 401 | `unauthorized` | A valid player session is required |
| 404 | `not_found` | Unknown operation, including attempts to write a wallet or score |
| 409 | `conflict` | A match already credited a different winner, or a transaction conflicted |
| 503 | `database_disabled` / `unavailable` | Persistent API disabled or database unavailable |

## Storage and recovery

[Migration 0004](../migrations/0004_economy.sql) requires the account schema. The game server supplies the verified winner and match ID to the internal award function. A duel accepts a single winner. Team awards require a recorded winning seat and are unique per match and account. Concurrent submissions wait for the first writer. An identical retry succeeds without a second entry. A conflicting winner causes the game transaction to fail. Keep database write access and execution of the SQL function restricted to trusted backend roles.

Balances and scores are derived from the same ledger. Ranking aggregates all eligible entries, so a page limit bounds response size only. The database retains ledger IDs, account and match references, rewards and timestamps across restarts, with no automatic expiry. Authenticated players can see names, account IDs, scores and ranks on the board. Win totals also reveal earned coins under this fixed reward rule. Wallet history remains private to the owner.

Back up match state and the ledger together. To roll back to an older schema, stop writes and restore a consistent pre-upgrade snapshot with its matching server. Dropping the ledger loses both rewards and retry protection.

## Server-issued items

A first confirmed win grants one `victory_pin` for the `first_win` achievement. Subsequent wins still earn the ordinary wallet award. The match, wallet record and item grant commit in one transaction. The account and achievement key protects against repeat grants. A second uniqueness constraint protects the source result. The database stores each grant once and derives inventory counts from that history.

- `inventory.catalog` lists the server's item codes and titles.
- `inventory.list` returns the signed-in player's item codes and quantities.
- `inventory.history` returns the player's achievement, source match, item, quantity and grant time in Unix seconds.

All three operations take `{}`. Clients cannot set a recipient, grant a reward or change it through a profile or save. There is no item transfer, spending or storefront. [Migration 14](../migrations/0014_rules.sql) credits an existing winner only when the winning match agrees with its ledger entry. The earliest matching ledger entry supplies the source. An interrupted response can be reconciled with `match.get`, `wallet.history` and `inventory.history`.

Run `python3 tools/alpha.py extensions` after building. It checks a forged request, a forced grant failure, concurrent winning turns, a repeat after restart and another account's view.

In [team games](team-game.md) each winner receives 10 coins and 1 point. The first win across all games grants a single victory pin. Identify a payout by both match and account. The final board and all payments commit together.

## Read and close a season

Use [`season.top`](../api/season.json) with `{}` for the current UTC calendar month. Send `{"month":"2026-02","limit":10}` for February. The response contains `starts_at`, `ends_at`, `closed` and rows with `rank`, `account_id` and `score`. Pass the last rank as `after` to continue. The default limit is 20, with 1–100 allowed. A future month or invalid format returns 400.

One point goes to each winner in the ledger. The final server write determines the month for the whole match, including all team awards. February includes its first midnight and excludes March 1 at 00:00 UTC. A game started in February and won at that boundary counts only in March. Declined or expired games, losses and accounts disabled at the time of calculation are excluded. Equal scores use ascending account ID.

The first request after a month ends for that month stores the entire ranking, even when a single row was requested. Later account changes, retries and restarts leave those places intact. A new month starts empty. Closing has no prizes and leaves lifetime scores, wallets and history intact. Keep the database clock synchronized. A win dated in an already closed month fails with 409 until the clock is corrected.

[Migration 24](../migrations/0024_competition.sql) uses the earliest recorded award as the finish time for older completed matches. Back up finish times and results with the ledger. After building, run `python3 -B tools/seasons.py` on the local PostgreSQL 16 tools to check boundary times and retries on disposable data.
