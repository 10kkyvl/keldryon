---
name: keldryon-sdk
description: Connect a local game using the Lua, Go, Rust, TypeScript or Godot SDK and verify saves, rooms and recovery.
license: Apache-2.0
---

# Connect a game with an SDK

For Keldryon `vX.Y.Z`, check the server tag and look for `SHA256SUMS` on [GitHub Releases](https://github.com/10kkyvl/keldryon/releases). Use [SDK packages](https://10kkyvl.github.io/keldryon/docs/packages/), `docs-en.md` and `skills-en.zip` from that release. If packages are pending, use source from the same commit.

Find a Keldryon checkout. Read [the example guide](https://10kkyvl.github.io/keldryon/docs/clients/). Select the SDK matching the game. Use synthetic accounts and disposable databases. Keep tokens, tickets and player data out of code, command arguments and logs.

1. Check `python3 -B sdk/generate.py --check` from the repository root. Read the operation in api/*.json and its role in sdk/roles.py. Use the source under sdk/lua, sdk/go, sdk/rust or sdk for TypeScript and Godot. Keep administrator and server clients out of player builds.
2. Run `cargo build --locked`. Pick lua, go, rust, ts or godot. For instance, `python3 -B tools/examples.py --guest go` verifies two guests without a database. Expect `guest=ok`. A new guest gets a new identity after disconnect.
3. With local PostgreSQL 16 tools, run `python3 -B tools/examples.py --sdk go`. Expect `level=1`, a saved profile and no remaining session. Substitute the selected language. If necessary pass `--engine` and a native Godot executable.
4. Try `--replay go` to verify one receipt for a repeated save. Reuse the entire original request on explicit retry. For interrupted secret storage run `--rotation go`. Preserve pending credentials through a durable save callback. Never copy the test's session cleanup to an account with other devices.

Report the client, exact test, observed state and any skipped live check. A client generated from a schema still needs a live server test.
