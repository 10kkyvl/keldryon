# Two local Godot players

For a separate project, [install an SDK from GitHub](packages.md). The steps below use the source checkout.

Use Godot 4.8 stable or 4.7.2 (standard edition), Python 3.11+ and the
[PostgreSQL 16 tools](../CONTRIBUTING.md). From the repository root run

```sh
cargo build --locked
python3 -B tools/godot.py --require-engine
```

If `godot` is outside PATH, pass `--engine` followed by the executable. On macOS, for an app named `Godot 4.8.app` in Downloads, use

```sh
python3 -B tools/godot.py --require-engine --engine "$HOME/Downloads/Godot 4.8.app/Contents/MacOS/Godot"
```

The default starts two headless processes. Add `--show` to watch both
windows play automatically on a desktop. The launcher checks generated
models even when the engine is absent. Without `--require-engine` a missing
engine reports that the scene was skipped. This proves generation only.

The [launcher](../tools/godot.py) creates an isolated PostgreSQL cluster,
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

Copy [client.gd](../sdk/client.gd) and [operations.gd](../sdk/operations.gd)
into the same directory in your Godot project. Create one client per scope
and add it to the scene tree before use. For example, given an existing
player session in memory

```gdscript
const Client = preload("res://operations.gd")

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

Copy `sdk/guest.gd` into your Godot project and add an instance as a child node. For a full example use the WebSocket tab on [the example page](clients.md). Run `python3 -B tools/examples.py --guest godot` from a checkout with a built server. The script starts two native clients, checks delivery, leaves and reconnects. Browser exports cannot send the required upgrade header.

Call `await guest.open(port)`, then `guest.create()` and `await guest.next()`. Check the local error first and inspect the returned event before reading a room code. Admission allows six seconds. Waiting for an event allows 65 seconds. Close the guest before reconnecting. A new connection starts outside any room.

For persistent RPCs keep `client.gd`, `operations.gd` and `rotation.gd` together. Add the client to the scene tree before a call. Check `reply.has("data")` even after HTTP 200. For secret changes, create a rotation node with the same port. Its `rotate_secret` callback must save the record atomically and return true. If the saved record contains `next`, use `resume_rotation`. See [interrupted storage](auth.md).
