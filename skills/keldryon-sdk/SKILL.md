---
name: keldryon-sdk
description: Connect a local game using the Lua, Go, Rust, TypeScript or Godot SDK and verify saves, rooms and recovery.
license: Apache-2.0
---

# Connect a game with an SDK

For Keldryon `vX.Y.Z`, check the server tag and look for `SHA256SUMS` on [GitHub Releases](https://github.com/10kkyvl/keldryon/releases). Use [SDK packages](https://10kkyvl.github.io/keldryon/docs/packages/), `docs-en.md` and `skills-en.zip` from that release. If packages are pending, use source from the same commit.

Find a Keldryon checkout. Read [the example guide](https://10kkyvl.github.io/keldryon/docs/clients/). Select the SDK matching the game. Use synthetic accounts and disposable databases. Keep tokens, tickets and player data out of code, command arguments and logs.

1. Check `python3 -B sdk/generate.py --check` from the repository root. Read the operation in api/*.json and its role in sdk/roles.py. Use the source under sdk/lua, sdk/go, sdk/rust or sdk for TypeScript and Godot. Keep administrator and server clients out of player builds.
2. Run `cargo build --locked`. Pick lua, go, rust, ts or godot. For instance, `python3 -B tools/examples.py --guest go` verifies two guests without a database. Expect `guest=ok`. In v1 reconnecting creates a new guest. Run `python3 -B tools/examples.py --resume go` for v2. Expect `resume=ok` and request a full game snapshot after a history gap.
3. With local PostgreSQL 16 tools, run `python3 -B tools/examples.py --sdk go`. Expect `level=1`, a saved profile and no remaining session. Substitute the selected language. If necessary pass `--engine` and a native Godot executable.
4. Try `--replay go` to verify one receipt for a repeated save. Reuse the entire original request on explicit retry. For interrupted secret storage run `--rotation go`. Preserve pending credentials through a durable save callback. Never copy the test's session cleanup to an account with other devices.

For [Keycloak sign-in](https://10kkyvl.github.io/keldryon/docs/auth/), keep the studio bridge, client secret and identity grant on the studio server. After the browser setup in CONTRIBUTING.md run `python3 -B tools/oidc.py`. Verify that both sign-in methods return the saved profile, a second provider user with matching contact details stays separate and local login works after stopping Keycloak.

The [Unity preview](https://10kkyvl.github.io/keldryon/docs/sdk/) is installed from source separately. Run `python3 -B sdk/generate_unity.py --check`. Document the .NET test and the editor scene test separately. Confirm the outcome in Godot and verify that closing the scene during a move discards its delayed reply.

Report the client, exact test, observed state and any skipped live check. A client generated from a schema still needs a live server test.

For a session that expires during a save or wait, run `python3 -B tools/player_session.py go`. Obtain application approval, confirm the same account and read state again before retrying any write. On account change close sockets and clear old events. Try `python3 -B tools/arena_clients.py go` with a trusted port map for a race.

For a remote client, start with the [HTTPS and WSS drill](https://10kkyvl.github.io/keldryon/docs/gateway/). Configure trusted HTTPS origins in the game. Refuse unknown worker IDs. With the Docker images and client tools installed, run `python3 -B tools/edge.py --engine godot`. Verify one committed move and a snapshot after a lost reply. For team commands compare `team.get` with the submitted version before taking another action.
