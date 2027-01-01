# Two local Godot players

For a networked game, configure [HTTPS, WSS and trusted node addresses](gateway.md). Numeric port examples run on loopback.

For a separate project, [install an SDK from GitHub](packages.md). The steps below use the source checkout.

Use Godot 4.8 stable or 4.7.2 (standard edition), Rust and the
[PostgreSQL 16 tools](../CONTRIBUTING.md). From the repository root run

```sh
cargo build --locked
cargo xtask godot --require-engine
```

If `godot` is outside PATH, pass `--engine` followed by the executable. On macOS, for an app named `Godot 4.8.app` in Downloads, use

```sh
cargo xtask godot --require-engine --engine "$HOME/Downloads/Godot 4.8.app/Contents/MacOS/Godot"
```

The default starts two headless processes. Add `--show` to watch both
windows play automatically on a desktop. The launcher checks generated
models even when the engine is absent. Without `--require-engine` a missing
engine reports that the scene was skipped. This proves generation only.

The [launcher](../xtask/src/clients/godot.rs) creates an isolated PostgreSQL cluster,
starts the Rust server on a free loopback port and stages the
[scene](../examples/godot/pair.tscn) together with the generated SDK.
Two disposable accounts receive login credentials on standard input only.
The scene has no exported secrets. Use the launcher to supply both players.

The [scene script](../examples/godot/pair.gd) logs in, creates or joins an
invitation-only lobby and accepts a match. Both clients read committed moves.
A new session recovers the game on each side. The second player tries a
stale version during their own turn and checks that the server returns
409 and leaves the snapshot unchanged. The runner compares both final
snapshots and verifies one award again after restarting the server.

## Use the generated client

[Install the Godot SDK](packages.md#godot) beside `project.godot`. Godot provides `preload()`. Keldryon supplies [operations.gd](../addons/keldryon/operations.gd) and [client.gd](../addons/keldryon/client.gd) together in `addons/keldryon/`. You do not need to write or generate these files. If the resource cannot be found, check for a nested `addons/addons/` directory.

Create one client per role and add it to the scene tree before use. This example uses a player token already in memory.

```gdscript
const Client = preload("res://addons/keldryon/operations.gd")

func read_match(port: int, token: String, match_id: int) -> void:
    var player = Client.new(port, "player", token)
    add_child(player)
    var reply = await player.rpc_match_get({"match_id": match_id})
    if reply.status == 200 and reply.has("data"):
        var state: Dictionary = reply.data
        # state.turn_id can be null outside active play.
    player.queue_free()
```

Use `Client.new(port)` for anonymous operations. Keep administrative
credentials out of games. A failed operation has `status` and `error`, with
zero for a missing HTTP status. There is a six-second deadline, no redirect
following and no automatic retry. Read state after uncertain writes.

The generated `MODELS` dictionary maps RPC names to exact input and output
shapes. Each generated method validates dictionary keys, arrays, field
omission and null separately. Omit optional fields by leaving the key out.
Numeric magnitudes must fit the safe integer range even inside arbitrary
JSON. Integral numbers become Godot integers after validation. Fractions
use double precision. Runtime limits are 96 nested levels and 4 MiB per
response. See the [TypeScript guide](sdk.md) for shared contract generation
and [compatibility checks](compatibility.md).

## Native guest rooms and account recovery

The add-on includes `res://addons/keldryon/guest.gd`. Add an instance as a child node. For a full example use the WebSocket tab on [the example page](clients.md). Run `cargo xtask examples --guest godot` from a checkout with a built server. The script starts two native clients, checks delivery, leaves and reconnects. Browser exports cannot send the required upgrade header.

Call `await guest.open(port)`, then `guest.create()` and `await guest.next()`. Check the local error first and inspect the returned event before reading a room code. Admission allows six seconds. Waiting for an event allows 65 seconds. Close the guest before reconnecting. A new connection starts outside any room.

For persistent RPCs keep `client.gd`, `operations.gd` and `rotation.gd` together. Add the client to the scene tree before a call. Check `reply.has("data")` even after HTTP 200. For secret changes, create a rotation node with the same port. Its `rotate_secret` callback must save the record atomically and return true. If the saved record contains `next`, use `resume_rotation`. See [interrupted storage](auth.md).

## Restore a native room connection

Run `cargo xtask examples --resume godot --engine godot` after building the server. In [the example](../sdk/examples/resume.gd) both nodes call `await guest.open(port, true)` to select v2. After joining, send with `guest.say(guest.room, text, guest.next_sequence)` and await the echo with `await guest.next()`.

After a transport error call `await guest.resume()` on the same node. For a controlled pause call `guest.disconnect_for_resume()` first. When `guest.gap` is true, fetch the full state from your game. A successful `left` frees the seat. `close()` also forgets the local proof. Native WebSocketPeer does not expose the HTTP status of a rejected upgrade to this client. Treat a failed handshake as a transport error and avoid retry loops beyond the [seat deadline](protocol.md).

## Play an Arena match

The [native example](../sdk/examples/arena.gd) uses Godot 4.8, Node 26 as the opponent and [PostgreSQL 16 tools](clients.md). From the repository root after `cargo build --locked`, run `cargo xtask arena-clients godot --engine godot`. Replace the last argument with the engine path as needed. Expect `godot + ts worker arena=ok`. The launcher swaps lanes, checks both API clocks and removes its temporary database.

Add an instance of `arena.gd` beside the player node. After [dispatch](dispatch.md), use your `rpc_arena_ticket` response in `await arena.open(id, seat.data, ports)`. Map only trusted names to loopback ports. Read `await arena.next()`, call `arena.send(true)` and continue reading until `terminal`. Check `winner_id` and use `rpc_match_get` after settlement for the recorded winner.

For [resumable play](arena.md), use `await arena.open_active(port, token, id)`. Once `state.ready`, call `arena.send(true, state.accepted[state.seat] + 1)`. Check `error` before using each reply. Calling `arena.close()` cancels a pending read with `cancelled`. A disconnect or refused upgrade gives `transport`. An expired ticket window gives `ticket_expired` at the RPC.
