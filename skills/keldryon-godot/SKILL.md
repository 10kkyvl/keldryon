---
name: keldryon-godot
description: Integrate the Keldryon Godot client and test the two-player scene. Use for generated RPC bindings, engine setup or scene troubleshooting.
license: Apache-2.0
---

# Godot integration

For Keldryon `vX.Y.Z`, check the server tag and look for `SHA256SUMS` on [GitHub Releases](https://github.com/10kkyvl/keldryon/releases). Use [SDK packages](https://10kkyvl.github.io/keldryon/docs/packages/), `docs-en.md` and `skills-en.zip` from that release. If packages are pending, use source from the same commit.

Find the matching checkout and read [Godot setup](https://10kkyvl.github.io/keldryon/docs/godot/), examples/godot/pair.gd and sdk/client.gd. Use the standard Godot 4.8 stable or 4.7.2 engine, Rust and a local PostgreSQL 16 tool directory.

Use `const Client = preload("res://addons/keldryon/operations.gd")`. Confirm the installed SDK includes both that file and its sibling `client.gd`. The user need not write them.

1. Run `cargo xtask generate --check`. Treat sdk/operations.gd as generated from api/*.json. Do not edit generated signatures independently.
2. Build with `cargo build --locked` and run `cargo xtask godot --require-engine`. Use the launcher's --engine option if necessary. Keep the run headless unless the user asks for windows.
3. Verify the two local clients reach the same final match state and a single award. Keep player credentials in the test launcher's input channel. Do not serialize tokens in a scene or inspector field.

If the engine is missing, report the missing run explicitly. Generation alone only checks bindings. Return the scene path, engine version, observed outcome and any unverified steps.

For native guest rooms use res://addons/keldryon/guest.gd and run `cargo xtask examples --guest godot`. For interrupted credential storage use sdk/rotation.gd and `--rotation godot`. Inspect the data or error field even after HTTP 200.

To restore a seat, run `cargo xtask examples --resume godot`. Use `await guest.open(port, true)` and `await guest.resume()` after a disconnect. Read each echo. On `guest.gap` ask the game for a full snapshot.

For Arena run `cargo xtask arena-clients godot --engine godot`. Read the terminal state before closing. A failed WebSocket upgrade can surface as `transport` on Godot. Check ticket expiry at `arena.ticket` and verify the durable result with `match.get`.

For native Godot 4.8 pass `Client.https(origin, ca)` to the client and socket helpers. Keep certificate checks enabled. Test `cargo xtask edge --engine godot --only godot` after preparing the [gateway fixture](https://10kkyvl.github.io/keldryon/docs/gateway/).
