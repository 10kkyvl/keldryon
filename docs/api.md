# Persistent game API

Use a dedicated local database for one game. The service accepts a PostgreSQL URL or keyword parameters such as `host=127.0.0.1 dbname=keldryon user=keldryon` if a local database and role already exist. Make credentials available only to the processes that require them. A private Unix socket is also supported. Clear the database setting to return to guest-only mode.

Use the [TypeScript SDK](sdk.md) to check request and response shapes. For a containerized server, follow [Compose and recovery](operations.md).

## Contracts

Send a JSON object to `POST /v1/rpc/<operation>` with `Content-Type: application/json`. Use `{}` when there are no arguments. Use a loopback IP or `localhost` and the same origin for browser requests. Cross-origin calls are unsupported. Anonymous callers can use `auth.register`, `auth.login` and the local provider entry point `auth.login_external`. For all other player requests use `Authorization: Bearer <token>`. Keep the long-lived secret separate. Guest WebSocket tickets cannot authorize RPCs.

| Area | Guide | Schemas |
| --- | --- | --- |
| Accounts and sessions | [Registration and rotation](auth.md) | [auth](../api/auth.json) |
| Data | [Ownership and versions](data.md) | [data](../api/data.json) |
| Social | [Groups, chat and inbox](social.md) | [social](../api/social.json) |
| Notifications | [Cursor and recovery](notifications.md) | [stream](../api/stream.json) |
| Parties | [Roster and confirmation](party.md) | [party](../api/party.json) |
| Lobby | [Invitations and reconnect](lobby.md) | [lobby](../api/lobby.json) |
| Game | [Matchmaking and turns](game.md) | [game](../api/game.json) |
| Team matches | [Party queues and results](team-game.md) | [team](../api/team.json) |
| Monthly ranking | [Closed standings](economy.md) | [season](../api/season.json) |
| Elimination | [Brackets](game.md) | [tournament](../api/tournament.json) |
| Audience | [Invited spectators](game.md) | [spectator](../api/spectator.json) |
| Economy | [Ledger, rank and inventory](economy.md) | [economy](../api/economy.json) |
| Administration | [Access and audit](#administration) | [admin](../api/admin.json) |
| Placement | [Workers and drain](cluster.md) | [cluster](../api/cluster.json) |
| Revisions and dedicated games | [Dispatch](dispatch.md) | [dispatch](../api/dispatch.json) |
| Capacity | [Quotes, reservations and limits](budget.md) | [budget](../api/budget.json) |

In the schemas, `?` on a field name means it may be omitted. On a scalar type it permits null. A single element in an array describes each entry. IDs are positive safe integers. The clock units are specified separately in each guide. The [integration scenario](../tools/scenarios/journey.py) connects the services with two real players on a disposable local installation.

## Recovery

HTTP 200 returns the operation's response object. Failures have one string field, for example `{"error":"invalid_input"}`. The body limit is 16 KiB. Missing JSON content type gives 415, exceeding the limit gives 413. Invalid JSON, duplicate authorization headers or query parameters give 400. Requests without a local host or with a foreign browser origin give 403. The server sends no session cookies.

A 401 requires a valid credential. For 403 verify the caller's permissions. Some private records use 404 to hide their existence. On a 409 read fresh state and decide whether the action still applies. Respect 429 limits. A 503 with `database_disabled` means the service started in guest mode. A timeout, lost response or `unavailable` may leave a write's outcome unknown. Never blindly retry a registration, secret rotation, chat send, match move or other mutation.

API credentials have distinct roles. The owner can delegate studio proofs to the `identity` role and dedicated game allocation and assignments to `dispatcher`. Use separate credentials. Worker draining and rule changes stay with the owner. See [roles and incident history](console.md). The two `server.*` operations require a separate per-match token. `arena.ticket` and `match.revision` are participant operations.

## Administration

Use the [console](console.md) or supply the server's separate operator key with the admin operations. The web app and the API use the same origin. Timestamps are Unix seconds. `admin.overview` reports player, session and game counts. `admin.players` searches by exact lowercase prefix, returns 25 at a time, and accepts the last page's `next` as `after`. `admin.sessions` accepts an account ID and returns its live session metadata.

`admin.revoke` deletes all session rows for an account. `admin.access` disables or re-enables an account. Disabling revokes sessions, releases any temporary party seat and removes a pending queue ticket. Enabling requires a new login. Repeating the current status is a no-op. The revoked count includes any expired rows still present. `admin.audit` returns the last 50 actions by descending event ID. Every successful revoke or access change and its event commit together. The process key belongs to the owner. See [roles and tokens](console.md#roles-and-tokens) for delegated support and operator access, staff revocation and chat moderation. The account audit does not identify the individual operator.

## Extending the counter game

[Rules](../src/api/rules.rs) defines a typed handler for each compiled variant. Add a variant to `Ruleset`, its stable queue key and its `Rules` implementation. A handler receives the actor, turn owner, database time and deadline in milliseconds, remaining count, last take and requested take. The host rejects invalid actors and late actions, applies the movement and persists the result. Assign a new [revision](upgrade.md#change-the-rules-for-future-games) for a rule change and keep the old handler available for running games. Register a default revision in a migration when adding a new key. Deploy the same handlers on every writer.

[Queue and match code](../src/api/game.rs) owns admission, turn versions, deadlines and lease verification. [Economy](../src/api/economy.rs) issues rewards in the same transaction. The second [rule example](game.md#choosing-rules) reuses the same network, session and reward paths. A game with a different state shape needs its own typed state and schema. The server loads no third-party modules at runtime.

## Request limits

For an isolated test set `KELDRYON_RATE_LIMITS=1` on every worker before startup. The default is off. The existing ticket, connection, queue and sign-in limits apply either way. All numbers below are fixed windows starting at the first request.

| Scope | Shared budget |
| --- | --- |
| Source IP on one listener | 16 simultaneous admitted requests or sockets. Every 10 seconds allow 6 sign-ins including registrations, 24 guest ticket or upgrade requests combined and 240 other RPCs |
| Project database | 6,000 RPCs including up to 120 sign-ins per 60 seconds across participating processes |
| Player account | 240 RPCs per 60 seconds across sessions and nodes |

RPCs spend admission even if the operation fails. Signing in starts a new session without resetting the account budget. Shared windows use PostgreSQL and a separate transaction. Guest rooms work independently of PostgreSQL. Health probes and the static console remain available. Each listener tracks up to 1,024 sources. When the table fills, new sources must wait for cleanup. These limits apply to admission, not individual WebSocket messages.

On HTTP 429 `rate_limited`, wait for `Retry-After` (10 seconds for source limits, 60 for shared windows). A new request does not extend a full window. For an expired seat, join again with a fresh ticket. Never automatically resend a write whose outcome is unknown. Read the current state first.

By default the direct socket identifies the source. Set `KELDRYON_TRUSTED_PROXY` only to the exact address of a controlled proxy that replaces `X-Forwarded-For` with a single client IP. From that proxy, missing, repeated or malformed values yield HTTP 400 `invalid_source`. Other peers' forwarding headers are ignored. Leave it unset when unrelated local clients share the proxy's source IP. Keep the listener private.

After building, run `python3 -B tools/admission.py` with the [local PostgreSQL tools](../CONTRIBUTING.md). Expect `Admission OK`. The test uses synthetic requests, two workers, a separate game, contention for the last request and an expired window.
