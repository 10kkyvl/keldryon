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
| Economy | [Ledger, rank and inventory](economy.md) | [economy](../api/economy.json) |
| Administration | [Access and audit](#administration) | [admin](../api/admin.json) |
| Placement | [Workers and drain](cluster.md) | [cluster](../api/cluster.json) |
| Revisions and dedicated games | [Dispatch](dispatch.md) | [dispatch](../api/dispatch.json) |
| Capacity | [Quotes, reservations and limits](budget.md) | [budget](../api/budget.json) |

In the schemas, `?` on a field name means it may be omitted. On a scalar type it permits null. A single element in an array describes each entry. IDs are positive safe integers. The clock units are specified separately in each guide. The [integration scenario](../tools/scenarios/journey.py) connects the services with two real players on a disposable local installation.

## Recovery

HTTP 200 returns the operation's response object. Failures have one string field, for example `{"error":"invalid_input"}`. The body limit is 16 KiB. Missing JSON content type gives 415, exceeding the limit gives 413. Invalid JSON, duplicate authorization headers or query parameters give 400. Requests without a local host or with a foreign browser origin give 403. The server sends no session cookies.

A 401 requires a valid credential. For 403 verify the caller's permissions. Some private records use 404 to hide their existence. On a 409 read fresh state and decide whether the action still applies. Respect 429 limits. A 503 with `database_disabled` means the service started in guest mode. A timeout, lost response or `unavailable` may leave a write's outcome unknown. Never blindly retry a registration, secret rotation, chat send, match move or other mutation.

API credentials have distinct roles. Only the owner may issue studio proofs, inspect or drain workers, check or change rule defaults and allocate dedicated games. The two `server.*` operations require a separate per-match token. `arena.ticket` and `match.revision` are participant operations.

## Administration

Use the [console](console.md) or supply the server's separate operator key with the admin operations. The web app and the API use the same origin. Timestamps are Unix seconds. `admin.overview` reports player, session and game counts. `admin.players` searches by exact lowercase prefix, returns 25 at a time, and accepts the last page's `next` as `after`. `admin.sessions` accepts an account ID and returns its live session metadata.

`admin.revoke` deletes all session rows for an account. `admin.access` disables or re-enables an account. Disabling revokes sessions, releases any temporary party seat and removes a pending queue ticket. Enabling requires a new login. Repeating the current status is a no-op. The revoked count includes any expired rows still present. `admin.audit` returns the last 50 actions by descending event ID. Every successful revoke or access change and its event commit together. The process key belongs to the owner. See [roles and tokens](console.md#roles-and-tokens) for delegated support and operator access, staff revocation and chat moderation. The account audit does not identify the individual operator.

## Extending the counter game

[Rules](../src/api/rules.rs) defines a typed handler for each compiled variant. Add a variant to `Ruleset`, its stable queue key and its `Rules` implementation. A handler receives the actor, turn owner, database time and deadline in milliseconds, remaining count, last take and requested take. The host rejects invalid actors and late actions, applies the movement and persists the result. Assign a new [revision](upgrade.md#change-the-rules-for-future-games) for a rule change and keep the old handler available for running games. Register a default revision in a migration when adding a new key. Deploy the same handlers on every writer.

[Queue and match code](../src/api/game.rs) owns admission, turn versions, deadlines and lease verification. [Economy](../src/api/economy.rs) issues rewards in the same transaction. The second [rule example](game.md#choosing-rules) reuses the same network, session and reward paths. A game with a different state shape needs its own typed state and schema. The server loads no third-party modules at runtime.
