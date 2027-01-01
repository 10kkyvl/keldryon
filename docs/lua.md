# Connect a game with Lua 5.4

For a networked game, configure [HTTPS, WSS and trusted node addresses](gateway.md). Numeric port examples run on loopback.

For a separate project, [install an SDK from GitHub](packages.md). The steps below use the source checkout.

Use the [Lua SDK](https://github.com/10kkyvl/keldryon/tree/main/sdk/lua) on desktop Lua 5.4. Copy `keldryon.lua` and the entire `keldryon/` directory together onto your Lua search path. The generated file contains LuaLS annotations for completion. The network calls block, so keep them off the render loop.

## Try a room

Configure LuaRocks for the same interpreter that `lua -v` reports. Install LuaSocket and dkjson. Guest sockets also need luaossl and the OpenSSL development headers. Run from the repository root with Python 3.11+.

```sh
luarocks install luasocket
luarocks install dkjson
luarocks install luaossl
cargo build --locked
python3 -B tools/examples.py --guest lua
```

Expect `lua guest=ok`. If a module is missing, check LuaRocks paths for this interpreter with `luarocks path`. In your game call `k.open_guest(port)`, send a command with `guest:send` and read the next event with `guest:next()`. After `guest:close()`, open a fresh connection and rejoin with the new identity.

## Return to the same guest seat

Use `k.open_recoverable_guest(port)` for both players before creating or joining a v2 room. Run the [example](../sdk/lua/examples/resume.lua) with the same setup.

```sh
python3 -B tools/examples.py --resume lua
```

Expect `lua resume=ok`. After the `joined` event, send each `say` with `seq = guest.next_sequence`. Read your echo with `guest:next()` before using the next number. Repeating an accepted number produces `invalid_sequence`.

After a transport failure or `guest:close()`, call `guest:resume()` on that object. Keep the returned guest for subsequent calls. It has the same ID and a new socket. The SDK keeps the proof private. Only the original process can restore the seat, for up to 15 seconds and within the original session deadline. A confirmed `leave` releases the seat. If the server still sees a connection, retry `still_connected` briefly. On `invalid_resume`, open a new guest and join again.

`guest.cursor` tracks the last message returned to the game. When `guest.gap` is false, read missed messages with `guest:next()`. If the room's recent history was too short, `guest.gap` is true and the cursor has advanced to the current head. Request a fresh game snapshot before applying more updates.

## Read the player's profile

Run `python3 -B tools/examples.py --sdk lua` with the [database tools](clients.md). In the live session before logout, use the account returned by registration or login.

```lua
local k = require("keldryon")
local player = assert(k.player(port, account.token))
local profile, err = player:profile_get({owner_id = account.id})
if not profile then
    return nil, err.code
end
return profile.data, profile.version
```

`k.public` is for registration and login. Keep `k.admin` and `k.server` in trusted services. Use `k.null` for JSON null and `k.array()` for an empty JSON array in a save. Leave optional keys out to omit them. Failures return `nil, err` with `err.status` and `err.code`.

Calls and guest admission have a six-second deadline. A guest can wait 65 seconds for the start of an event. A read timeout ends that connection. For a lost batch reply, preserve the request and its ID before sending. For [secret rotation](auth.md), pass a persistence function to `k.rotate_secret`. Return true only after an atomic write. Use `k.resume_rotation` with the saved pending record after an interruption.

## Play an Arena match

The [Lua example](../sdk/lua/examples/arena.lua) needs the WebSocket dependencies above, Node 26 as the opponent and [PostgreSQL 16 tools](clients.md). From the repository root after `cargo build --locked`, run `python3 -B tools/arena_clients.py lua`. Expect `lua + ts worker arena=ok`. The launcher swaps lanes, checks both API clocks and removes its temporary database.

After [dispatch](dispatch.md), use your `player:arena_ticket({match_id = id})` response in `k.open_arena(id, ticket, ports)`. Map only trusted names to loopback ports. Use `local arena <close>` to release the socket. Read `arena:next()`, call `arena:send(true)` and continue reading until `terminal`. Check `winner_id` and confirm the recorded winner with `player:match_get` after settlement.

For [resumable play](arena.md), call `k.open_active_arena(port, token, id)`. Once `state.ready`, use `arena:send(true, state.accepted[state.seat + 1] + 1)`. Lua arrays begin at one. Reads after `arena:close()` give `cancelled`, a disconnect gives `transport` and an expired ticket window gives `ticket_expired` at the RPC.
