# Changes

## Unreleased

- Moved repository tooling to a separate [Rust package](CONTRIBUTING.md#run-the-rust-tools). Run `cargo xtask check` for the local suite and `cargo xtask generate` for all six clients. The old Python entry points have been removed. Use `cargo xtask help` for operator, recovery and package commands. Update job scripts and install SQLite development headers before switching. To roll back the tooling, use the scripts and SDKs from the previous checkout together. No game database migration or protocol change is required.
- Updated Godot examples to load `res://addons/keldryon/operations.gd` directly from the installed add-on.

- Added the [Unity SDK](docs/unity.md) to shared generation, package checks and automatic GitHub Release uploads. The sixth package, `keldryon-unity.tgz`, supports local public and player RPCs. Develop on Unity 6.7 LTS and check compatibility with 2022.3 LTS. The v0.4.0 downloads stay unchanged.
- Added server dependency notices to the crate and Docker build, including the Rust library notices in the image. The documentation site now includes the Vite and Rolldown notices.
- Added [source comparison and license checks](docs/releases.md) before SDK publication. Previously published tags and downloads stay unchanged.

## 0.4.0 · Public alpha

- [Link a local Keycloak account](docs/auth.md) through a studio backend. The optional Node.js example uses the existing sign-in API. Local login remains available if Keycloak goes offline.
- Check startup with `keldryon doctor` and [play a first game](docs/install.md) with the Go SDK. The [C# preview](docs/sdk.md) is separate from the five SDK packages.
- Added [monthly standings](docs/economy.md), [knockout tournaments and private spectator views](docs/game.md), [delegated service keys and incident history](docs/console.md), and [player data export](docs/data.md).
- Back up before [migrations 0024 and 0025](docs/upgrade.md). Roll back with the earlier binary and database copy, retaining new writes separately. Rehearse [scheduled backup checks](docs/recovery.md), [offline recovery and one-node updates](docs/byos.md) and [package inspection](docs/releases.md).

- Added [HTTPS, WSS and trusted worker routing](docs/gateway.md) to the five SDKs. Numeric ports still use loopback. The studio proxy is optional.
- Play [2v2](docs/team-game.md) with individual results and rewards. Build a server with [your own Rust rules](docs/custom-rules.md). Back up before [migration 0023](docs/upgrade.md). Restore the original database and binary together to roll back.
- Reused fixed Arena queries per connection and reduced database round trips. Added a [concurrent race test](docs/multiload.md) and a [two-host recovery drill](docs/failover.md).

- Added [private lobby sockets](docs/lobby.md), application-led sign-in examples and [Arena races](docs/arena.md) in all five SDKs. The opt-in API mode restores revision 1 races after a disconnect or owner change.
- Recover pending server assignments with [admin.assign and admin.assignment](docs/dispatch.md). [Owner metrics](docs/operations.md) default to off. Back up before [migrations 0021 and 0022](docs/upgrade.md).

- All five SDKs can [resume a guest room](docs/protocol.md) over `/v2/ws` for up to 15 seconds. Check for a replay gap before continuing. Both protocols now bound queued bytes per guest and room. A slow client may receive close code 4002.
- Added [turn recovery](docs/recovery.md) for Sparks and Stride, database interruption checks and [optional admission limits](docs/api.md#request-limits). Back up schema 18 before applying [migrations 0019 and 0020](docs/upgrade.md). Roll back with the previous database copy and binary.

- [Install the five SDKs](docs/packages.md) from a matching GitHub release. Each release includes installation checks, a Go module tag, EN/RU guides, AI skills and SHA-256 checksums. Existing source imports keep working.
- Added SDKs for [Lua](docs/lua.md), [Go](docs/go.md) and [Rust](docs/rust.md). All five clients share one generator and role map. TypeScript now offers named methods alongside `call`. Godot adds guest sockets and recoverable secret rotation. [Examples](docs/clients.md) include rooms, saves, explicit replay and interrupted credential updates. The site highlights code at build time. Existing RPC names and stored data are unchanged.
- Added Russian documentation, localized search and skill downloads. [Run a profile example](docs/clients.md) or switch between Lua, TypeScript, Go and Rust in the API reference. The two-player scene now accepts Godot 4.8 stable and 4.7.2.
- Adopted the [Apache License 2.0](LICENSE) for Keldryon. Added the [documentation site](https://10kkyvl.github.io/keldryon/), searchable RPC reference, [setup guide](docs/install.md) and [AI skills](docs/skills.md). The site starts in dark mode and remembers your theme choice locally. Step through a [room example](https://10kkyvl.github.io/keldryon/#room-title) to see which clients receive a message.
- Added a [guide index](docs/README.md) and public checks for documentation drift. Run `python3 tools/docs.py` for a quick check or [test the regression checks](CONTRIBUTING.md#check-the-tests) in a disposable copy.
- [Restore](docs/operations.md#restore-into-a-new-database) now requires a fresh connection to confirm the first migration before reporting success. The [recovery drill](docs/recovery.md) checks rollback after both a mid-data interruption and a missing archive tail. The backup format and command syntax are unchanged.
- Added an optional regional registry, generation fencing, draining, per-worker capacity, a trusted SDK routing map and pinned revisions for existing and new games.
- Added a [standalone real-time race](docs/arena.md) with two WebSocket players, one-use tickets, a bounded fixed clock, per-game accounting and a [dedicated worker handoff](docs/dispatch.md). Replaying the result cannot duplicate rewards.
- Added two-stage secret changes and a local bridge for a trusted studio that authenticates its own players. Existing clients retain the original login and rotation operations.
- Migrations 0016–0025 require the matching binary. Back up first and upgrade a separate copy. Exclude pending credentials, worker registrations and dispatches during restore. Reconfigure workers before accepting new games. For [rollback](docs/upgrade.md), stop writes, preserve later records separately and switch to the previous snapshot and binary.

## 0.3.0 · Local preview

- Added a frozen v1 compatibility check, a TypeScript guest client and a generated Godot client with a two-player scene. The [installed client](docs/compatibility.md) stays on v1.
- Added linked test identities, atomic object batches with receipts, a private save slot example, temporary parties and cursor-based inbox delivery.
- Added delegated support and operator credentials, chat reporting, muting and invitation blocking. The existing administrator key remains the owner key.
- Added a second compiled counter rule, queue isolation by rule, a catalog and a first-win grant ledger. Existing verified wins receive one item per winner.
- Migrations 0011–0015 require the matching server. Stop writers, back up before upgrading, migrate a restored copy and verify existing players, results and grants. For [rollback](docs/upgrade.md), stop new writes, preserve them separately and use the previous snapshot with its matching binary. Reissue staff grants after restoring an archive.

- Match creation now checks lobby presence or the waiting ticket and available slots at the same instant, even after waiting on another transaction. Expired candidates are skipped in queue order.
- Retrying an existing group invitation to an enabled account after a friendship ends returns `changed: false`. Friend requests and invitations wait for concurrent changes to the recipient's account status before sending a notification.
- The SDK reports interrupted response bodies as transport errors with the HTTP status. It rejects out-of-range numbers inside nested JSON. The console keeps the last saved policy visible if history is unavailable and retains the reservation ID after an incomplete or unrelated receipt.
- The fixes above retain their original response shapes. Regenerate both clients for the added operations.

## 0.2.0 · Local preview

- Added signed offline selection, rollback, local authorization, replay rejection and operator revocation. The application can run independently after revocation. See [studio operation](docs/byos.md) and [upgrade tests](docs/upgrade.md).
- Added `match.route`, process-specific leases, fencing epochs and two-server failure drills. An active lease on another node returns `409 not_owner`. PostgreSQL rolls back an RPC transaction left idle for one second by a stalled writer. Read the route and the saved turn before acting.
- Added five administrator operations, the Budget console tab, paginated JSON statements and project isolation checks. Limits are off by default. Enabling them enforces available slots at match creation. Prices are local examples. `429 capacity_full` and `409 budget_exceeded` are recoverable without purchasing anything.
- Updated TypeScript schemas and the client for 64 operations. The existing guest wire protocol is unchanged.
- Migrations 0009 and 0010 require the matching server. Stop all writers, take a backup with the previous build and migrate a restored copy. Start only the intended version against each database. For rollback, preserve new writes separately, stop the new processes and switch to the corresponding older snapshot and binary. Sessions and ownership leases are excluded from new backups. Reconcile budget events and credentials on restore.

## 0.1.0 · Local prototype

Initial local prototype with loopback health, one-use guest tickets, bounded WebSocket rooms, a self-checking demo and signal shutdown.

- Active guests now expire 15 minutes after admission. Clients that previously kept a socket alive indefinitely must request a fresh ticket and rejoin. The server attempts close code 4001 (`session_expired`). No session or room survives a server restart. Reverting to the previous binary restores the previous timeout behavior.
- Added language-neutral v1 request and response fixtures with decoder and loopback tests.
- Added a schema version migration and an isolated PostgreSQL test. No application database is created or upgraded on startup.
- Added an optional persistent Alpha with accounts, session revocation, versioned profiles and objects, friends, private group chat, notifications, lobbies, matchmaking, an authoritative two-player game and a transactional reward ledger.
- Added JSON RPC schemas, generated TypeScript bindings, a local Web Console, a separate readiness probe, Compose and backup tooling, and a bounded relay benchmark. Guest clients can continue using the existing wire format without a database.
- To upgrade an existing test database, stop writes, keep a pre-upgrade backup, and run `cargo run --locked -- migrate` with the intended database configured. Migrations 0002–0008 require the matching server. Roll back by restoring the previous snapshot to a separate database and running the corresponding binary. Newer writes stay in the upgraded database. Review old credentials and invalidate stale sessions before reuse.
