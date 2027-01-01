# Save your first player profile

For C#, see [installing the Unity SDK and playing against Godot](unity.md).

For your own game, [install an SDK from GitHub](packages.md). To run the examples, use the checkout.

Create a disposable account, save level 1, read it back and sign out. Choose [Lua](lua.md), [TypeScript](sdk.md), [Go](go.md), [Rust](rust.md) or [Godot](godot.md). Each SDK uses the same local API. The HTTP tab also shows how to make requests without an SDK.

## Run one program

Start in the [repository root](install.md) with Rust and Python 3.11+. The test launcher starts the server for you. For the WebSocket tab, no database is needed. Two clients join a room and exchange a message. Expect `guest=ok`.

To save a profile, install the [PostgreSQL 16 tools](../CONTRIBUTING.md). Run as a regular user. If `initdb` is outside PATH, set `KELDRYON_PG_BIN` to its directory. For example, with Node 26 run `cargo build --locked` and `python3 -B tools/examples.py --sdk ts`. Expect `ts level=1`. The launcher checks the stored profile and logout before deleting the temporary database.

Use `lua`, `go`, `rust` or `godot` instead of `ts` for another SDK. If Godot is outside PATH, append `--engine` and the executable path. Without a language the launcher checks four clients. Add `--engine` to include Godot. The [interactive examples](https://10kkyvl.github.io/keldryon/docs/clients/#example) show the exact source and command for each tab.

## Use your own local server

Start a server with a [migrated test database](api.md). The following commands create a new player on that server. Logging out leaves the profile in the database. Use disposable data. For Godot, follow the [scene setup](godot.md).

| SDK | From the repository root with a local server on port 7350 |
| --- | --- |
| Lua | `(cd sdk/lua && PORT=7350 lua examples/profile.lua)` |
| TypeScript | `PORT=7350 node sdk/examples/profile.mts` |
| Go | `(cd sdk/go && PORT=7350 go run ./examples/profile)` |
| Rust | `PORT=7350 cargo run --locked --manifest-path sdk/rust/Cargo.toml --example profile` |

Choose SDK in the [RPC reference](https://10kkyvl.github.io/keldryon/api/profile.get/) to insert a call before logout. Open “Create the client” for the expected variable. Substitute the actual player ID and version. The [HTTP examples](https://github.com/10kkyvl/keldryon/tree/main/examples/http) provide the `rpc` helper on the HTTP tab. Keep operator and dedicated server credentials out of player code.

## If a request fails

| Symptom | What to check |
| --- | --- |
| HTTP 503 | Start with a migrated database. The room demo runs without one. |
| HTTP 409 during registration | That name already exists. Use the launcher for a fresh database. |
| HTTP 409 on save | Version 0 creates a profile. Read the current version before [replacing data](data.md). |
| HTTP 401 | Use the session token from this run. Logout invalidates it. |
| Timeout during a write | Read current state. A lost reply can follow a committed write. |

Run `python3 -B tools/examples.py --replay ts` to verify that a repeated save gets the same receipt. Use `--rotation ts` to rehearse [recovery](auth.md) if saving credentials fails after confirmation. Replace `ts` with your SDK. Both scenarios use disposable data.

## Return after a disconnect

For [room v2](protocol.md), try `python3 -B tools/examples.py --resume ts` with the same server build. Replace `ts` with `lua`, `go`, `rust` or `godot`. Expect `resume=ok`. The clients check the sender, two missing events, a duplicate command, a history gap and a final leave. All five examples work without a database.

## Continue after interruption

Use `python3 -B tools/player_session.py ts` for confirmed sign-in after expiry, or `python3 -B tools/arena_clients.py go` for a [race between SDKs](arena.md). Substitute `lua`, `go`, `rust`, `ts` or `godot`. Both need PostgreSQL 16. The launchers accept `--engine PATH` and run all five clients when no language is selected.
