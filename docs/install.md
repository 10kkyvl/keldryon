# Install Keldryon

Run a game room on Linux or macOS using Git and [stable Rust with Cargo](https://rustup.rs/). The demo starts a temporary server and three clients. It needs no database, account or cloud key.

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

The server, the room demo and `cargo test --locked` run with Rust alone. Python 3.11+ runs the integration checks. Those scripts create test servers, connect several players and clean up. The full suite reads Cargo.toml with Python’s built-in `tomllib`.

## Connect a client

For Lua, TypeScript, Go or Rust, [save your first profile](clients.md). The example includes the server setup for a disposable test.

With Node 26 and Python 3.11+ installed, run this from the checkout. It uses a separate server on a free port, even if you stopped the previous one.

```sh
cargo build --locked
python3 -B tools/guest.py
```

Open [the TypeScript example](sdk.md#guest-rooms-without-postgresql) to connect to your own process. Use a fresh guest ticket per connection. See [the wire protocol](protocol.md) for create, join, say and leave.

For an authoritative two-player race without a database, use Python 3.11+ after the build.

```sh
python3 -B tools/arena.py
```

The [race guide](arena.md) explains the server clock and seat assignments.

## Add persistence

Install PostgreSQL 16 with its development tools. Run as a non-root user with `initdb`, `pg_ctl`, `postgres`, `psql`, `createdb`, `pg_dump` and `pg_restore` together. To try the RPCs on disposable data, run the following after building.

```sh
KELDRYON_PG_BIN="$(pg_config --bindir)" python3 -B tools/alpha.py
```

The test creates an isolated cluster and removes it on exit. For a database you intend to keep, follow [the database setup](../README.md#persistent-alpha) and [RPC guide](api.md) or [local Compose instructions](operations.md). Use a dedicated database, role and operator key for each project. A `database_disabled` response means the current process has no configured database.

For two game windows, follow [the Godot example](godot.md). For AI-assisted setup, install a [project skill](skills.md).

## Before inviting players

Use synthetic data on a trusted development machine. The alpha uses plaintext connections. Never expose the server publicly or put bearer credentials in URLs, screenshots or logs. Review [security](../SECURITY.md) before experimenting with persistence.
