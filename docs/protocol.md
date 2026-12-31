# Local protocol v1

Use HTTP/1.1 on the configured loopback listener. No query parameters. One request per connection.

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

## Replay the examples

The [room fixture](../fixtures/v1/room.json) is an ordered JSON array for clients in any language. Open three independent guest sockets numbered 1–3. Follow the steps in file order.

1. Select the socket named by `client`. If `send` is an object, substitute the aliases below and encode it as a single JSON text message. If it is a string, send its contents verbatim to exercise malformed JSON. If absent, only read.
2. Read the next text event on that socket. On `hello`, bind the client number to the returned numeric ID. On successful `create`, bind the expected room alias (`R` or `S`) to the returned code. Each guest and room must be distinct.
3. Substitute the bound values in `id`, `from` and string `room` fields of commands and expected events. Compare the entire decoded event with `expect`, ignoring object key order and whitespace outside strings.

Client 2 attempts to impersonate client 1 with `{"op":"say","room":"R","from":1,"text":"forged"}`. Expect `{"event":"error","code":"invalid_command"}`. Client 3 belongs to S and tries `{"op":"say","room":"R","text":"outside"}`. Expect `{"event":"error","code":"not_member"}`. The next successful sends check that both rooms still work and no unexpected event precedes the expected replies.

Run `cargo test --locked fixtures` to check the inline JSON examples against the fixture and replay it through the server decoder and real loopback WebSockets.
