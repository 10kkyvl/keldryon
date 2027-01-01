# Guest rooms over WebSocket

Choose `/v1/ws` for a fresh guest on every connection. Choose `/v2/ws` for a short reconnect window and ordered replay. The two versions use separate rooms on the same process. Neither needs PostgreSQL.

## Connect with v1

Use HTTP/1.1 on the configured loopback listener. No query parameters. One request per connection. The following steps describe v1.

1. `POST /v1/guest` with an empty body returns 201 and a plain 32-character random hexadecimal bearer ticket, with `Cache-Control: no-store`. Use within 30 seconds. At most 128 unspent tickets. A full pool returns 429 `ticket_limit`, entropy failure returns 503 `unavailable`.
2. Upgrade `GET /v1/ws` using RFC 6455, version 13, and `Authorization: Bearer <ticket>`. Use a client supporting custom headers. Never pass credentials in URLs. Malformed upgrades return 400 `bad_upgrade`. Missing, expired, invalid or consumed tickets return 401 `invalid_ticket`. Other routes or methods return 404 `not_found`. After a failed connection, obtain a fresh ticket.
3. On 101, wait for `{"event":"hello","id":1}`. The server assigns a numeric ID to this socket. IDs can repeat after restart.

## Session lifetime

The 30-second ticket controls admission. Redeeming it starts a separate 15-minute session. Inbound activity resets the 60-second idle timer. Pings, messages and room changes never extend the absolute deadline.

At the deadline the guest can no longer send or receive new room events. The server removes membership and attempts WebSocket close code `4001` with reason `session_expired`. A blocked write or lost transport can prevent a close frame. Data already written may still arrive. Other members retain their own deadlines. If the room becomes empty, its code stops working.

To continue, obtain a new ticket, connect again and join a room with the new guest ID. A session can end earlier on disconnect, inactivity, overload or shutdown.

## Room commands

Send one JSON object per UTF-8 text message. The route selects version 1. In these abbreviated examples replace `R` with the returned random room code. Share it only with intended peers.

| Client | Server |
| --- | --- |
| `{"op":"create"}` | `{"event":"joined","room":"R"}` |
| `{"op":"join","room":"R"}` | `{"event":"joined","room":"R"}` |
| `{"op":"say","room":"R","text":"hello"}` | Everyone currently in R including the sender gets `{"event":"message","room":"R","from":1,"text":"hello"}` |
| `{"op":"leave"}` | `{"event":"left"}` even if already outside a room |

Only one room per socket. Leaving keeps the session open. Disconnect also leaves. The last exit immediately destroys the code. An echo means the server accepted the event. A disconnected peer may miss it. Duplicate sends are independent events. No replay, history or reconnect reservation.

## Rejections

Recoverable failures go only to the requester, for example `{"event":"error","code":"not_member"}`.

| Code | When | Recovery |
| --- | --- | --- |
| invalid_command | Unknown op, malformed JSON, extra fields including sender, missing or wrong field type | Send the exact object shape |
| invalid_text | Empty or above 1024 UTF-8 bytes | Shorten text |
| already_joined | Create or join while inside a room | Leave first |
| no_room | Join with an unknown or retired code | Request a current code |
| not_member | Say outside the specified room, including a missing room | Join before sending |
| room_full / room_limit | Ninth member or 33rd live room | Wait for capacity |
| unavailable | Cannot issue a room code | Retry later |

A frame or assembled inbound message over 4096 bytes closes with 1009. Binary closes with 1003. Other invalid framing, saturation, network errors or timeouts can end the transport without a final event. Never infer delivery to others from a clean close. See [resource bounds](architecture.md).

## Replay the v1 examples

The [room fixture](../fixtures/v1/room.json) is an ordered JSON array for clients in any language. Open three independent guest sockets numbered 1–3. Follow the steps in file order.

1. Select the socket named by `client`. If `send` is an object, substitute the aliases below and encode it as a single JSON text message. If it is a string, send its contents verbatim to exercise malformed JSON. If absent, only read.
2. Read the next text event on that socket. On `hello`, bind the client number to the returned numeric ID. On successful `create`, bind the expected room alias (`R` or `S`) to the returned code. Each guest and room must be distinct.
3. Substitute the bound values in `id`, `from` and string `room` fields of commands and expected events. Compare the entire decoded event with `expect`, ignoring object key order and whitespace outside strings.

Client 2 attempts to impersonate client 1 with `{"op":"say","room":"R","from":1,"text":"forged"}`. Expect `{"event":"error","code":"invalid_command"}`. Client 3 belongs to S and tries `{"op":"say","room":"R","text":"outside"}`. Expect `{"event":"error","code":"not_member"}`. The next successful sends check that both rooms still work and no unexpected event precedes the expected replies.

Run `cargo test --locked fixtures` to check the inline JSON examples against the fixture and replay it through the server decoder and real loopback WebSockets.

## Resume a room with v2

Start with a fresh `POST /v1/guest` ticket. Upgrade `GET /v2/ws` with the same bearer header as v1. Wait for `hello`, then send `create` or `join`. A room from the other protocol returns `no_room`. Both versions share the 32-room limit and allow eight seats per room.

The following exchange uses `R` as the room code and `P` and `Q` as successive one-use proofs. Each real value is 32 hexadecimal characters. Keep the proofs private and in memory. Never put them in URLs, reports or logs. Send each JSON object as one text message.

```json
{"op":"create"}
{"event":"joined","room":"R","resume":"P","cursor":0,"next":1}
{"op":"say","room":"R","text":"hello","seq":1}
{"event":"message","room":"R","from":1,"text":"hello","seq":1,"cursor":1}
```

- `cursor` counts accepted messages in this room, including your own. Start at the value in `joined`. Advance it only after processing each consecutive message.
- `seq` counts accepted sends for your current seat. Use `next` starting at 1. Only the exact next integer succeeds. Repeats and skips return `invalid_sequence` without broadcasting or consuming a number. Invalid command shapes, including a client-supplied `from`, return `invalid_command`. Only the server assigns `from`.
- To leave permanently, send `leave` and wait for `left`. The server revokes your proof when it processes the command. Joining again starts a new sequence and proof at the current room cursor. A new seat cannot read earlier history.

### After a disconnect

A socket loss or WebSocket Close while joined holds the seat for up to 15 seconds from server detection. It counts toward capacity. The original 15-minute deadline always wins if earlier. For the same server process, upgrade `GET /v2/ws` again with the following headers alongside the WebSocket headers. Use the latest proof and the decimal cursor of the last processed event. This example assumes you processed event 1 and missed event 2.

```http
Authorization: Resume P
X-Keldryon-After: 1
```

A successful recovery starts with `resumed`. Replace the proof immediately. The ID and room stay the same.

```json
{"event":"resumed","id":1,"room":"R","resume":"Q","cursor":2,"next":2,"gap":false}
{"event":"message","room":"R","from":2,"text":"reply","seq":1,"cursor":2}
```

When `gap` is false, the server sends exactly the events after your supplied cursor through the cursor in `resumed`, in order, then live traffic. Keep the old processing cursor until you read the replay. If an echo was lost, check `next` before sending again. A higher value means the server already accepted that command. If unchanged, retry the original command with its original sequence.

Each v2 room keeps its latest eight messages within 12 KiB of encoded JSON in RAM. The first limit reached evicts the oldest entries. If any requested message is missing, `gap: true` skips the entire replay. Start from the returned cursor, request a full snapshot from your game and reconcile newer events before continuing. The relay has no game snapshot API. Leaving the last seat or losing the last reservation destroys the room, its code and its history. Restart clears every reservation and message.

| HTTP response | What to do |
| --- | --- |
| 400 `invalid_cursor` | Send a single unsigned decimal cursor from this seat. It must be at least the entry cursor and the last accepted resume position, and no higher than the room cursor. After a gap, use the returned cursor as the new minimum. |
| 401 `invalid_resume` | The proof is unknown, spent, revoked or expired. Obtain a fresh ticket and join again. |
| 409 `still_connected` | The old socket is still live or another upgrade is in progress. Retry only within the original window. |
| 503 `unavailable` | The room lacks space for recovery. Retry within the window. |

Only one concurrent upgrade can claim a seat. An abandoned upgrade releases the claim without extending the reservation. A race after HTTP 101 can still close the socket before `resumed`. Retry the last known proof within the window. If the server already rotated it and you missed the new proof, obtain a fresh ticket. Expired seats are checked on use and swept every second even without traffic.

## Outbound limits for both versions

A recipient can have 16 queued events and up to 16 KiB of outstanding JSON. The room limit is 96 KiB across recipients. Each copy costs its actual UTF-8 payload length including JSON escapes, through completion or cancellation of the write. WebSocket framing, control frames, network buffers and the v2 history are separate. A full recipient queue removes that guest. When a broadcast would exceed room capacity, the largest queued backlog is removed first. Other recipients keep FIFO order. Overload revokes the seat and can close with `4002 queue_full`. A blocked transport can end without a close frame. Reconnect with a fresh ticket.

Run `cargo test --locked demo::resume` for loopback recovery and `cargo test --locked rooms::limits` for the byte boundaries.

## Run a disconnect drill

With Node 26, run `python3 -B tools/guest.py` after `cargo build --locked`. The local relay fragments responses, then cuts the sender's connection after a second client sees the message but before the sender reads a complete echo. The uninterrupted case and both interrupted runs must deliver cursors 1, 2 and 3. Use `python3 -B tools/examples.py --resume ts` to exercise replay and a history gap.

When [admission limits](api.md#request-limits) are enabled, ticket requests, initial upgrades and resume attempts share a source budget. HTTP 429 `rate_limited` asks the client to wait 10 seconds. This does not extend the 15-second seat reservation.

## Private room for lobby members

Use a player session and a current [lobby seat](lobby.md) on a server with PostgreSQL. Connect all participants to the same process. Upgrade `GET /lobby` without a query string, with one `Authorization: Bearer <access>` and one `X-Keldryon-Lobby: 7` header. Substitute the decimal ID from `lobby.create` or `lobby.join`. Use the same local host and origin rules as for RPCs. Guest tickets, invitations and spectator rights grant no entry.

After HTTP 101 wait for the first event. In this example account 5 sends one UTF-8 text frame. All connected members of this lobby, including the sender, receive the last event.

```json
{"event":"joined","lobby_id":7,"id":5}
{"op":"say","text":"ready"}
{"event":"message","from":5,"text":"ready"}
```

The server supplies the account ID in `from`. Extra fields, a supplied identity, an unknown command or malformed JSON return an `error` event with code `invalid_command` to the caller. Text outside 1–1024 UTF-8 bytes returns `invalid_text`. The inbound frame and message limit is 4096 bytes. Binary input, overflow of the eight-message output queue, a stalled write or 60 seconds without input can end the connection. There is no replay. A new socket for the same seat on this process replaces the previous socket.

An invalid lobby header returns 400, an invalid session 401 and a missing seat 403. Enabled limits count the upgrade against the source, project and player windows (429). A disabled or unavailable database returns 503. The server checks session, account and seat again before accepting a command, before each delivery and after one second of inactivity. Loss of permission or a failed check ends the connection. An already authorized write can still arrive. Keep sending `lobby.heartbeat` over HTTP. Closing this socket leaves the reservation intact. Use `lobby.leave` to release it.
