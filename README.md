# Keldryon

Keldryon is a Rust backend for multiplayer games. Run a WebSocket room or a real-time race on your machine. Add PostgreSQL for sign-in, matchmaking, saves, social features and server-checked rewards.

**[0.4.0 Alpha](https://github.com/10kkyvl/keldryon/releases/tag/v0.4.0)** · [Website](https://10kkyvl.github.io/keldryon/) · [Русский](https://10kkyvl.github.io/keldryon/ru/) · [Install](docs/install.md) · [SDKs and examples](docs/clients.md) · [Documentation](docs/README.md) · [API](https://10kkyvl.github.io/keldryon/api/) · [AI skills](docs/skills.md) · [TypeScript](docs/sdk.md) · [Godot](docs/godot.md) · [Unity](docs/unity.md) · [Changelog](CHANGELOG.md)

Version 0.4.0 adds [regional placement and worker draining](docs/cluster.md), [studio sign-in](docs/auth.md) and [dedicated game servers](docs/dispatch.md). Use synthetic data on trusted machines. Put a [studio HTTPS and WSS gateway](docs/gateway.md) in front of private listeners for a closed pilot. Start a [2v2 game](docs/team-game.md) or [compile your own Rust rules](docs/custom-rules.md).

Try the [same program in five languages](https://10kkyvl.github.io/keldryon/docs/clients/#example). All six SDKs use the RPC definitions in `api/*.json`. The [Unity SDK](docs/unity.md) supports public and player RPCs on loopback. Use the source package for v0.4.0. Future releases include `keldryon-unity.tgz`. The code tabs show runnable programs from the checkout. [Install an SDK](docs/packages.md) from a matching [GitHub release](https://github.com/10kkyvl/keldryon/releases) once its `SHA256SUMS` file is available. Until then use the checkout examples.

## First room

Install Git and stable Rust with Cargo (tested with 1.99.1). The demo and `cargo test --locked` need no database or Python. The full check uses Python 3.11+ to run several tools and read Cargo manifests.

```sh
git clone https://github.com/10kkyvl/keldryon.git
cd keldryon
cargo run --locked -- demo
```

The [demo client](src/demo.rs) starts a temporary loopback listener on an OS-assigned port. Three independent clients use real TCP and WebSocket connections. A sends a message, B verifies the sender, C checks its own room with a control event. A leaves and B keeps playing. The demo checks deletion, drops the connections and joins the server even on failure. Expect this line after compilation

```text
OK guests=3 rooms=2 A->B=hello C=isolated remaining_tasks=0 remaining_rooms=0
```

For 30 sequential cycles with elapsed time and local delivery percentiles use

```sh
cargo run --locked -- demo 30
```

The optional count accepts 1–100. Each sample times one A-to-B delivery including A's echo. The total also covers guest setup, controls and teardown. This measures a local debug run with a co-located client.

To try a [real-time game](docs/arena.md) on Linux or macOS, run `python3 -B tools/arena.py` with Python 3.11+ after the demo. Two WebSocket clients race in a separate server process and check the result.

To try [two guests and a complete game](docs/install.md) using only the Go SDK, run `python3 -B tools/first_game.py` with Go 1.26, Python 3.11+, PostgreSQL 16 tools and Rust. It creates a temporary database, verifies one reward and removes the cluster.

## Troubleshoot startup

Run `cargo run --locked -- doctor` before starting a server. A guest setup needs no database. With `KELDRYON_DATABASE_URL` set, the check reads the schema and active game versions without migrating or claiming a worker slot. If the port is busy, try `KELDRYON_PORT=0 cargo run --locked -- doctor`. For a missing migration, back up first and [test the upgrade](docs/upgrade.md) on a copy. An unexpected schema requires the matching binary.

From a source checkout, `python3 -B tools/doctor.py` also checks Cargo and Rust versions and tells you if the debug executable is missing.

## Keep a server running

```sh
cargo run --locked
```

In another terminal check liveness. Expect HTTP 200 and `ok`. Stop with Ctrl-C or SIGTERM on Unix.

```sh
curl -fsS http://127.0.0.1:7350/healthz
```

| Environment | Default | Accepted |
| --- | --- | --- |
| KELDRYON_HOST | 127.0.0.1 | IPv4 or IPv6 loopback address |
| KELDRYON_PORT | 7350 | 0–65535, zero chooses a free port printed on startup |
| KELDRYON_DATABASE_URL | unset | PostgreSQL connection string with explicit host and database. Enables the persistent API |
| KELDRYON_ADMIN_TOKEN | unset | Separate admin key, 32–128 ASCII letters, digits, `-` or `_`. Requires a database |
| KELDRYON_NODE_NAME | unset | Unique logical worker name, 1–32 lowercase letters, digits or hyphens, starting with a letter |
| KELDRYON_NODE_REGION | unset | Region label with the same format, 1–16 characters |
| KELDRYON_NODE_SLOTS | unset | 1–10000 concurrent matches on this worker |
| KELDRYON_ARENA_RESUME | 0 | Set to 1 for command-driven [Arena](docs/arena.md) on `/arena` or fixed for timed play. Requires PostgreSQL |
| KELDRYON_METRICS | 0 | Set to 1 to read [local counters](docs/operations.md) at `/metrics` using the owner credential and PostgreSQL |
| KELDRYON_RATE_LIMITS | 0 | Set to 1 on every node for [source, account and project limits](docs/api.md#request-limits) |
| KELDRYON_TRUSTED_PROXY | unset | Optional single proxy IP with limits enabled. Only trust a proxy that overwrites X-Forwarded-For |
| KELDRYON_CONTAINER | 0 | Use 1 only inside an isolated container. Overrides a valid loopback host with all IPv4 interfaces. Publish to loopback only |

Set all three worker settings together with a database to enable [placement](docs/cluster.md). The first worker activates placement for that database. A registered worker must have a fresh heartbeat to pass readiness.

The demo always uses a temporary listener and no database. `GET /healthz` checks liveness. `GET /readyz` also probes PostgreSQL when configured.

## Persistent Alpha

For a self-cleaning trial, install PostgreSQL 16 tools as described in [Contributing](CONTRIBUTING.md), then run

```sh
cargo build --locked
python3 tools/alpha.py
```

The trial includes [studio sign-in and recoverable secret changes](docs/auth.md), regional pairing and a real worker with two clients. In a separate game, two players become friends, form a group, chat and play [Twelve Sparks](docs/game.md). The server restarts mid-game with administration disabled. The players resume and the winner receives one reward. The test removes the local cluster on exit.

For an older installation, migrate a restored copy and keep its prior binary and database together for [rollback](docs/upgrade.md). Version 0.4.0 requires migrations through 0025.

To keep data, prepare an empty database owned by a dedicated local role. Set `KELDRYON_DATABASE_URL` in the process environment using the private socket or local database address. Run `cargo run --locked -- migrate` and then `cargo run --locked` in the same environment. Startup checks schema versions. See [the RPC guide](docs/api.md) for the full workflow.

To administer this database, supply a separate randomly generated `KELDRYON_ADMIN_TOKEN` to the server and visit `http://127.0.0.1:7350/console/`. The administrative API is disabled when the key is absent.

- [Lua](docs/lua.md), [Go](docs/go.md) and [Rust](docs/rust.md) clients for RPC and guest rooms
- [TypeScript SDK and Node guest rooms](docs/sdk.md)
- [Unity Package Manager and a C# match against Godot](docs/unity.md)
- [Two-player Godot scene](docs/godot.md) and [installed client compatibility](docs/compatibility.md)
- [Link a Keycloak account](docs/auth.md) using the optional [studio backend example](examples/oidc/bridge.mjs)
- [Private save slots and atomic writes](docs/data.md)
- [Temporary parties](docs/party.md), [notifications](docs/notifications.md) and [moderation](docs/social.md)
- [Compiled rules](docs/api.md#extending-the-counter-game) and [server-issued inventory](docs/economy.md)
- [Web Console and player access](docs/console.md)
- [Local Docker Compose, backup and restore](docs/operations.md)
- [Relay benchmark and measurements](docs/benchmarks.md)

## Operate and recover a game

The PostgreSQL API includes 126 operations. The following drills use only disposable data. Build the current binary first. Use a non-root Unix account with the PostgreSQL 16 tools for database tests and the system OpenSSL CLI for signed releases.

| Run from the project root | Expected outcome |
| --- | --- |
| `python3 -B tools/arena.py` | Two WebSocket clients run a [standalone race](docs/arena.md) without PostgreSQL. The `keldryon arena` command reads one assignment from stdin |
| `python3 -B tools/cluster.py` | [Local workers](docs/cluster.md) compete for the last slot, drain and recover |
| `python3 -B tools/match_cost.py` | [Dedicated server handoff](docs/dispatch.md), delivery counts and a single award on replay |
| `python3 tools/byos.py --test` | [Local control](docs/byos.md) accepts an approved signed release, rejects replay, rolls back and revokes access |
| `python3 tools/recovery.py` | [A new cluster](docs/recovery.md) resumes the game with new sessions and the admin API disabled |
| `python3 tools/failover.py` | [Two instances](docs/failover.md) recover when a process stops or loses database connectivity before a write or after commit |
| `python3 -B tools/match_recovery.py` | [Recover a counter game](docs/recovery.md) from a checkpoint and up to three commands. Check damage, a retired revision and a single award |
| `python3 -B tools/admission.py` | Check admission on two workers, a separate game and a temporary database lock |
| `python3 tools/alpha.py budget` | [Monthly limits](docs/budget.md) reject overbooking without ending an active match |
| `python3 tools/projects.py` | [Two projects](docs/projects.md) have separate credentials, capacity and recoverable statements |

See [offline installation](docs/releases.md) for the operator commands, [cross-version rollback](docs/upgrade.md) for a rehearsal with two trusted builds and [multi-process latency](docs/multiload.md) for the release benchmark. The budget uses example resource prices and applies real match admission limits. No infrastructure is purchased or provisioned.

## Boundaries

Redeem the guest ticket within 30 seconds. An open session ends after 60 seconds of inactivity or at the 15-minute limit, whichever comes first. Activity and changing rooms cannot extend that limit. In v1, obtain a new ticket and rejoin with a new identity to continue.

For brief interruptions, [opt in to room v2](docs/protocol.md) on both clients. Reclaim the same seat within 15 seconds and before the original session ends. The five WebSocket clients expose replay and an explicit history gap. From a checkout with the binary built, run `python3 -B tools/examples.py --resume ts` with Node 26. Replace `ts` with `go`, `rust`, `lua` or `godot` for [the other SDKs](docs/clients.md). Guest recovery needs no database. The standalone Arena race ends if a seat disconnects. Use [API-hosted Arena](docs/arena.md) for checkpoints and authenticated rejoining. [Private lobby sockets](docs/lobby.md) use `/lobby` with a live account session. To recover a lost worker assignment see [dispatcher recovery](docs/dispatch.md).

Local development only. HTTP, WebSocket and the database connection use plaintext. Keep the whole environment private. Anyone with a room code and a guest ticket can join while space remains. Restart drops guest rooms. Accounts, sessions and game data survive in the configured database. Keep different games in separate databases with different roles and operator keys. There is no shared-schema tenant isolation, email recovery or hosted service. Never expose this listener publicly.

See the [wire contract](docs/protocol.md), [architecture and limits](docs/architecture.md), [data handling](PRIVACY.md), [security status](SECURITY.md) and [contribution guide](CONTRIBUTING.md).

## License

Keldryon, its SDKs and examples are available under the [Apache License 2.0](LICENSE). Third-party dependencies, fonts and icons retain their own licenses.

See the [server dependency notices](THIRD_PARTY_LICENSES.txt) and [website credits](https://10kkyvl.github.io/keldryon/notices.txt). Before redistributing a build, [check its contents and notices](docs/releases.md).

## Verify

With Python 3.11+, Git, curl, rustfmt and Clippy on Linux or macOS run

```sh
python3 tools/check.py
```

The suite includes the [v1 fixtures](fixtures/v1/room.json). Use `cargo test --locked fixtures` to replay them on their own. CI also runs the [migration check](CONTRIBUTING.md) with `python3 tools/postgres.py`. The migration and persistent API checks require local PostgreSQL tools. The guest demo works independently.
