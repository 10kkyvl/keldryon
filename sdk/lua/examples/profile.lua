-- Use a disposable database. Registration and the profile persist after logout.
local k = require("keldryon")
local port = assert(tonumber(os.getenv("PORT")))
local public = assert(k.public(port))
local account = assert(public:auth_register({ name = "example_sdk_lua" }))
local player = assert(k.player(port, account.token))

local ok, level = pcall(function()
    local saved = assert(player:profile_put({
        owner_id = account.id, version = 0, data = { level = 1 },
    }))
    local profile = assert(player:profile_get({ owner_id = account.id }))
    assert(profile.owner_id == account.id and profile.version == saved.version)
    assert(profile.data.level == 1)
    return profile.data.level
end)
assert(assert(player:auth_logout({})).revoked)
assert(ok, level)
print("level=" .. level)
