# Save your first player profile

Create a test account, save level 1, read it back and sign out. The four examples use the same local HTTP API. They work without an SDK. For a typed client, see [TypeScript](sdk.md) or [Godot](godot.md).

## Run one program

From a checkout with Rust, Python 3.11+ and [PostgreSQL 16 tools](../CONTRIBUTING.md), choose a language below. Run as a regular user. Set `KELDRYON_PG_BIN` to the directory containing `initdb` and `pg_ctl` if they are outside PATH. For Lua 5.4, install LuaSocket and dkjson with LuaRocks. The other examples use Node 26, Go 1.26 or Cargo.

For example, to run the Lua version from a checkout with LuaRocks configured for Lua 5.4, use `luarocks install luasocket` and `luarocks install dkjson` once. Build the server with `cargo build --locked` and run `python3 -B tools/examples.py lua`. Substitute `ts`, `go` or `rust` to use another client.

The [test launcher](../tools/examples.py) creates a database and starts a server on a free port. Expect `level=1` after your language name. The launcher checks the stored profile and verifies that no sessions remain before removing the test database. To check all four, omit the language argument.

## Use an existing local test server

Run the source file directly from [examples/http](https://github.com/10kkyvl/keldryon/tree/main/examples/http). The default is port 7350. Set `PORT` to use another local port. The test account stays in that database after logout. Use only disposable data.

| Language | Run from the repository root |
| --- | --- |
| Lua | `lua examples/http/profile.lua` |
| TypeScript | `node examples/http/profile.mts` |
| Go | `go run examples/http/profile.go` |
| Rust | `cargo run --locked --manifest-path examples/http/rust/Cargo.toml` |

## If a request fails

| Symptom | What to check |
| --- | --- |
| HTTP 503 | Start the server with a [migrated database](api.md). The room demo runs without one. |
| HTTP 409 during registration | That name already exists. Use the launcher for a fresh database. |
| HTTP 409 on a save | Version 0 creates a profile. Read its current version before [replacing it](data.md). |
| HTTP 401 | Use the session token from this run. Logout invalidates it. |

The [RPC reference](https://10kkyvl.github.io/keldryon/api/) uses the same `rpc` helper. Paste a call inside the program before logout. Substitute IDs and versions returned by your server. Never include operator or dedicated server keys in a game client.
