local k = require("keldryon")
local port = assert(tonumber(os.getenv("PORT")))
local account = assert(assert(k.public(port)):auth_register({name = "example_replay_lua"}))
local player = assert(k.player(port, account.token))
-- Fixed ID for the first and only save on this disposable account.
local request = {
    request_id = "1234567890abcdef1234567890abcdef",
    puts = {{owner_id = account.id, name = "slot", version = 0, data = {level = 1}}}
}
local first = assert(player:object_batch(request))
local replay = assert(player:object_batch(request))
local slot = assert(player:object_get({owner_id = account.id, name = "slot"}))
assert(first.request_id == request.request_id and replay.request_id == first.request_id)
assert(first.versions[1] == slot.version and replay.versions[1] == slot.version)
assert(slot.data.level == 1)
assert(assert(player:auth_logout({})).revoked)
print("replay=ok")
