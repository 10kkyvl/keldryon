---
name: keldryon-godot
description: Integrate the Keldryon Godot client and test the two-player scene. Use for generated RPC bindings, engine setup or scene troubleshooting.
license: Apache-2.0
---

# Godot integration

For Keldryon `vX.Y.Z`, check the server tag and look for `SHA256SUMS` on [GitHub Releases](https://github.com/10kkyvl/keldryon/releases). Use [SDK packages](https://10kkyvl.github.io/keldryon/docs/packages/), `docs-en.md` and `skills-en.zip` from that release. If packages are pending, use source from the same commit.

Find the matching checkout and read [Godot setup](https://10kkyvl.github.io/keldryon/docs/godot/), examples/godot/pair.gd and sdk/client.gd. Use the standard Godot 4.8 stable or 4.7.2 engine, Python 3.11+ and a local PostgreSQL 16 tool directory.

1. Run `python3 sdk/generate.py --check`. Treat sdk/operations.gd as generated from api/*.json. Do not edit generated signatures independently.
2. Build with `cargo build --locked` and run `python3 -B tools/godot.py --require-engine`. Use the launcher's --engine option if necessary. Keep the run headless unless the user asks for windows.
3. Verify the two local clients reach the same final match state and a single award. Keep player credentials in the test launcher's input channel. Do not serialize tokens in a scene or inspector field.

If the engine is missing, report the missing run explicitly. Generation alone only checks bindings. Return the scene path, engine version, observed outcome and any unverified steps.

For native guest rooms use sdk/guest.gd and run `python3 -B tools/examples.py --guest godot`. For interrupted credential storage use sdk/rotation.gd and `--rotation godot`. Inspect the data or error field even after HTTP 200.

To restore a seat, run `python3 -B tools/examples.py --resume godot`. Use `await guest.open(port, true)` and `await guest.resume()` after a disconnect. Read each echo. On `guest.gap` ask the game for a full snapshot.

For Arena run `python3 -B tools/arena_clients.py godot --engine godot`. Read the terminal state before closing. A failed WebSocket upgrade can surface as `transport` on Godot. Check ticket expiry at `arena.ticket` and verify the durable result with `match.get`.

For native Godot 4.8 pass `Client.https(origin, ca)` to the client and socket helpers. Keep certificate checks enabled. Test `python3 -B tools/edge.py --engine godot --only godot` after preparing the [gateway fixture](https://10kkyvl.github.io/keldryon/docs/gateway/).
