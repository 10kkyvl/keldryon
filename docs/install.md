# Install Keldryon

Run a game room on Linux or macOS using Git and [stable Rust with Cargo](https://rustup.rs/). The demo starts a temporary server and three clients. It needs no database, account or cloud key.

## Check local settings

Before starting a persistent listener, run `cargo run --locked -- doctor`. Expect `guest` without a database or `accounts` with the PostgreSQL server version. The check briefly binds the port and reads the configured schema without registering a node or creating tables. If the port is busy, try `KELDRYON_PORT=0 cargo run --locked -- doctor`. Check a rejected setting by name. For an older schema, [back up and test migration on a copy](upgrade.md). An unexpected schema needs the matching binary. After building, `cargo xtask doctor` also checks local Cargo and Rust versions.

## Build and play

```sh
git clone https://github.com/10kkyvl/keldryon.git
cd keldryon
cargo run --locked -- demo
```

The first build downloads the dependencies pinned in Cargo.lock. Expect this line after compilation.

```text
OK guests=3 rooms=2 A->B=hello C=isolated remaining_tasks=0 remaining_rooms=0
```

A and B share a room. A sends `hello`. B receives it and the third player in another room receives only its own control message. Zero remaining rooms and tasks mean the demo finished and stopped its listener.

## Keep a server running

In the repository root, start a persistent process.

```sh
cargo run --locked
```

Check it from a second terminal. A healthy process returns `ok` with HTTP 200.

```sh
curl -fsS http://127.0.0.1:7350/healthz
```

If the port is busy, stop your own previous server or start with `KELDRYON_PORT=0 cargo run --locked`. Use the printed port in the URL. Stop the process with Ctrl-C. Guest rooms disappear on shutdown.

## Do I need Python?

No. The server, room demo, tests and developer tools are written in Rust. Run `cargo xtask help` from the repository root. Cargo compiles the tools on first use. On Ubuntu install `build-essential pkg-config libsqlite3-dev`, or use the Command Line Tools on macOS. Each SDK example also needs its own language or engine.

## Connect a client

For Lua, TypeScript, Go or Rust, [save your first profile](clients.md). The example includes the server setup for a disposable test.

With Node 26 and Rust installed, run this from the checkout. It uses a separate server on a free port, even if you stopped the previous one.

```sh
cargo build --locked
cargo xtask guest
```

Open [the TypeScript example](sdk.md#guest-rooms-without-postgresql) to connect to your own process. Use a fresh guest ticket per connection. See [the wire protocol](protocol.md) for create, join, say and leave.

Run a two-player race after the build. The server decides the result, and the race needs no database.

```sh
cargo xtask arena
```

The [race guide](arena.md) explains the server clock and seat assignments.

## Add persistence

Install PostgreSQL 16 with its development tools. Run as a non-root user with `initdb`, `pg_ctl`, `postgres`, `psql`, `createdb`, `pg_dump` and `pg_restore` together. To try the RPCs on disposable data, run the following after building.

```sh
KELDRYON_PG_BIN="$(pg_config --bindir)" cargo xtask alpha
```

The test creates an isolated cluster and removes it on exit. For a database you intend to keep, follow [the database setup](../README.md#persistent-alpha) and [RPC guide](api.md) or [local Compose instructions](operations.md). Use a dedicated database, role and operator key for each project. A `database_disabled` response means the current process has no configured database.

For two game windows, follow [the Godot example](godot.md). For AI-assisted setup, install a [project skill](skills.md).

## Before inviting players

Use synthetic data on a trusted development machine. The alpha uses plaintext connections. Never expose the server publicly or put bearer credentials in URLs, screenshots or logs. Review [security](../SECURITY.md) before experimenting with persistence.

## Finish a game with the Go SDK

Players only need the game client. For this developer exercise, install Rust, Go 1.26 and the [PostgreSQL 16 tools](../CONTRIBUTING.md) first. The complete test suite adds the other SDK toolchains. Run one command from the checkout as an unprivileged user.

```sh
cargo xtask first-game
```

The command builds the server and installs the local Go SDK archive into a temporary directory. Two guest clients exchange a message without a database. Two new accounts then play six turns in a disposable database. Look for `First game OK` and one reward. No server or database stays running.

The local report separates Go dependency download, compilation, guest play and the database exercise. The first message and first accepted move are timed from the start of each client. System tool installation happens before the measurement. Repeat the command to see how local build caches affect the result. If it reports a missing tool, install the named prerequisite and rerun the command.
