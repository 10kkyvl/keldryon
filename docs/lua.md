# Connect a game with Lua 5.4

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
