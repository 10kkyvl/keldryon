local k = require("keldryon")
local name, secret = assert(io.read("l")):match("^(%S+) (%S+)$")
local function origin(name)
    return assert(k.https(os.getenv(name), os.getenv("EDGE_CA")))
end
local a, b = origin("EDGE_A"), origin("EDGE_B")
local entry, owner = os.getenv("NODE_A"), os.getenv("NODE_B")
local id = assert(tonumber(os.getenv("MATCH_ID")))
local access = assert(k.public(a))
local token = assert(access:auth_login({ name = name, secret = secret })).token
local player = assert(k.player(a, token))
local me = assert(player:auth_me({}))
assert(assert(player:profile_get({ owner_id = me.id })).owner_id == me.id)

local guest <close> = assert(k.open_guest(a))
assert(guest:send({ op = "create" }))
assert(assert(guest:next()).event == "joined")
assert(guest:close())

local bad = assert(k.player(origin("EDGE_BAD"), token))
local _, err = bad:auth_me({})
assert(err and err.status == 0 and err.code == "transport")
local route = assert(player:match_route({ match_id = id }))
assert(route.node == entry and route.owner == owner)
local nodes = { [entry] = a }
local move = { match_id = id, version = 0, take = 1 }
_, err = k.routed_move_https(nodes, entry, token, move)
assert(err and err.status == 0 and err.code == "unknown_node")
nodes[owner] = b
local result = assert(k.routed_move_https(nodes, entry, token, move))
assert(result.source == "snapshot" and result.snapshot.version == 1 and result.snapshot.last_take == 1)
print("edge=ok")
