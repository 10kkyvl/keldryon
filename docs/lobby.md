# Private lobbies

Create a lobby, invite specific player accounts and start a two-player match. A lobby ID alone grants no access. A lobby has its own roster, separate from a [temporary party](party.md), a [chat group](social.md) and guest WebSocket rooms. Clients poll for invitations and presence.

Send a JSON object to `POST /v1/rpc/<operation>` with `Content-Type: application/json` and `Authorization: Bearer <access>`. The [session](auth.md) identifies the caller. All IDs are integers from 1 to 9007199254740991. See the [exact shapes](../api/lobby.json).

| Operation | Example body | Success (HTTP 200) |
| --- | --- | --- |
| `lobby.create` | `{"capacity":2}` | `{"lobby_id":7}` with the caller seated as owner |
| `lobby.invite` | `{"lobby_id":7,"account_id":9}` | `{"invited":true}` for a new invitation, false for a pending duplicate |
| `lobby.invitations` | `{}` | `{"invitations":[{"lobby_id":7,"owner_id":5,"expires_at":1798761600}]}` for the recipient, ordered by lobby ID |
| `lobby.join` | `{"lobby_id":7}` | `{"lobby_id":7}` for the invited account or an existing member retrying |
| `lobby.current` | `{}` | `{"lobby_id":7}` or `{"lobby_id":null}` if the account has no seat |
| `lobby.get` | `{"lobby_id":7}` | `{"lobby_id":7,"capacity":2,"owner_id":5,"members":[{"account_id":5,"present":true},{"account_id":9,"present":true}]}` in join order, visible only to members |
| `lobby.heartbeat` | `{"lobby_id":7}` | `{"present":true}` for the caller |
| `lobby.start` | `{"lobby_id":7}` | `{"match_id":4}` for a new ready check |
| `lobby.leave` | `{"lobby_id":7}` | `{"left":true}` if a seat was released, false if the caller had no seat there |

## Invitations and presence

Each account can hold one seat across up to 128 lobbies. A lobby holds 2–8 players including its owner. Only the owner can invite. Up to 16 invitations per lobby can be pending, each valid for five minutes. The expiration time is in Unix seconds rounded down. Repeating an invitation keeps the original deadline. An invitation reserves no capacity. A successful join consumes it. If a competing join takes the last seat, the other recipient can retry while their invitation remains valid.

A [player block](social.md#muting-and-blocking) cancels pending lobby invitations between the pair and prevents new ones in either direction. Existing seats stay in place. After unblocking, send a fresh invitation.

Creation and first admission start the presence timer. Send a heartbeat every 10 seconds. After **30 seconds** without a heartbeat the player appears absent. Their seat and ownership remain reserved until **90 seconds** from the last heartbeat or initial admission. Reading the roster and retrying a join leave these deadlines unchanged.

After losing a session, log in to the same account, call `lobby.current` and send `lobby.heartbeat` before the reservation expires. All sessions of the same account share one presence record. After expiry, a fresh invitation is required to rejoin.

When the owner leaves or expires, the longest-standing remaining member takes ownership, even if temporarily absent. Outstanding invitations from the departing owner are cancelled. The final exit removes the lobby.

## Exchange messages before a match

After creating or joining, open the [private WebSocket](protocol.md#private-room-for-lobby-members) on the same server process as the other players. Use your access token and the lobby ID. Wait for `joined` and compare its `id` with the account from `auth.me`. Send a `say` command. Each connected member sees the message with the author's account ID. An invitation alone grants no access. This channel carries no guest traffic and grants no match or spectator rights.

Keep calling `lobby.heartbeat` every ten seconds. Messages and WebSocket pings do not renew the reservation. After a disconnect, confirm the seat with `lobby.current` and reconnect with a valid session. A replacement socket takes over on that process with no history. Leaving and joining again creates a new seat, so the old socket loses access even if the account and lobby IDs stay the same. After a 401 sign in again. After a 403 check your membership before retrying.

## Starting a match

The server checks presence again after any wait for matchmaking or account locks. If either heartbeat is already 30 seconds old when the ready check would be created, the start fails with HTTP 409 and no match is recorded. A player with a reserved seat can send a heartbeat and try again.

Only the owner can call `lobby.start`. For [regional placement](cluster.md), supply the optional `region` string or use the receiving worker’s region. An unavailable region returns 503, a full pool returns 429. Neither failure creates a match or removes a lobby seat. Exactly two seats must be occupied and both members must be present. Neither player may be queued or in a live match or ready check. Both players use `match.current` to discover the match and `match.ready` to accept or decline. The owner moves first with a 60-second turn limit. The lobby remains open. Leaving it does not end a match, and match activity does not refresh presence. See the [game operations](../api/game.json).

## Errors and storage

Errors return an object such as `{"error":"forbidden"}`.

| HTTP | Code | Meaning |
| --- | --- | --- |
| 400 | `invalid_input` | Missing or extra fields, incorrect types or ranges, or inviting yourself |
| 401 | `unauthorized` | Missing or invalid session |
| 403 | `forbidden` | Blocked invitation, missing invitation, membership or owner rights, including inaccessible or expired lobbies |
| 404 | `not_found` | Unknown operation or missing or disabled target account |
| 409 | `conflict` | Capacity or invitation limit reached, membership conflict, inviting a member, failed start conditions or transaction conflict |
| 503 | `database_disabled` / `unavailable` | Persistent API disabled or database unavailable |

[Migration 0006](../migrations/0006_lobby.sql) stores lobby IDs, capacity, account IDs, join order, heartbeat times and invitation deadlines in PostgreSQL. Deadlines continue across restarts. A single exclusive transaction-scoped advisory lock orders all lobby requests before they check deadlines. Expired reservations, disabled members, empty lobbies and expired invitations are removed on the next successful lobby request. With no requests, rows can remain on disk. To roll back, stop writes and restore a database snapshot and matching server from before the migration.
