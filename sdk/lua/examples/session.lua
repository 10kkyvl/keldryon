-- tools/player_session.py stands in for the game's account UI on a private pipe.
local k = require("keldryon")
local port = assert(tonumber(os.getenv("PORT")))
local access = assert(k.public(port))
io.stdout:setvbuf("line")

local function confirmed_login(name)
    local secret = assert(io.read("l")):match("^resume (.+)$")
    assert(secret, "login cancelled")
    return access:auth_login({name = name, secret = secret})
end

local function denied(reply, err)
    assert(not reply and err.status == 401 and err.code == "unauthorized")
end

local function play()
    print("ready")
    local match_id = assert(tonumber(io.read("l")))
    local player = assert(k.player(port, io.read("l")))
    local me = assert(player:auth_me({}))
    local saved = assert(player:profile_put({owner_id = me.id, version = 0, data = {level = 1}}))
    local win = assert(player:match_move({match_id = match_id, version = 4, take = 3}))
    assert(win.winner_id == me.id)
    print("saved")

    for i, operation in ipairs({"save", "wait"}) do
        assert(io.read("l") == operation)
        if operation == "save" then
            denied(player:profile_put({owner_id = me.id, version = saved.version, data = {level = 2}}))
        else
            denied(player:notification_wait({after = 0}))
        end
        print("signed-out")
        local login = assert(confirmed_login(me.name))
        assert(login.id == me.id)
        player = assert(k.player(port, login.token))
        assert(assert(player:auth_me({})).id == me.id)
        -- Read a fresh view. No replay of the save or winning move.
        local profile = assert(player:profile_get({owner_id = me.id}))
        assert(profile.owner_id == me.id and profile.version == saved.version and profile.data.level == 1)
        local result = assert(player:match_get({match_id = match_id}))
        assert(result.winner_id == me.id and result.version == 5)
        assert(assert(player:wallet_get({})).coins == 10)
        assert(#assert(player:notification_list({})).notifications == i - 1)
        print("restored")
    end

    assert(io.read("l") == "read")
    denied(player:auth_me({}))
    print("signed-out")
    denied(confirmed_login(me.name))
    print("denied")
    return me.id
end

local previous = play()
local player = assert(k.player(port, io.read("l")))
assert(assert(player:auth_me({})).id ~= previous)
local profile, err = player:profile_get({owner_id = previous})
assert(not profile and err.status == 403 and err.code == "forbidden")
assert(assert(player:wallet_get({})).coins == 0)
assert(#assert(player:notification_list({})).notifications == 0)
assert(assert(player:auth_logout({})).revoked)
denied(player:auth_me({}))
print("session=ok")
