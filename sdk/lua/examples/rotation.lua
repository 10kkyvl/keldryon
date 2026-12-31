-- Disposable database only. In production use protected, atomic durable storage.
local k = require("keldryon")
local port = assert(tonumber(os.getenv("PORT")))
local public = assert(k.public(port))
local account = assert(public:auth_register({ name = "example_rotate_lua" }))

-- Simulate a failed local write after the server committed confirmation.
local saved
local result, err = k.rotate_secret(port, account, function(record)
    if not record.next then return false end
    saved = record
    return true
end)
assert(not result and err.code == "storage" and saved.next)
local proposal = saved.next
local resumed = assert(k.resume_rotation(port, saved, function(record)
    saved = record
    return true
end))
assert(resumed.changed and saved.secret == proposal and not saved.next)
local player = assert(k.player(port, saved.token))
local me = assert(player:auth_me({}))
assert(me.id == account.id and me.name == account.name)

-- Only this fresh test account has exactly one other session, created by
-- confirmation. Real applications must preserve other devices' sessions.
local sessions = assert(player:auth_sessions({})).sessions
assert(#sessions == 2 and sessions[1].current ~= sessions[2].current)
local orphan = sessions[1].current and sessions[2] or sessions[1]
assert(assert(player:auth_revoke({ id = orphan.id })).revoked)
assert(#assert(player:auth_sessions({})).sessions == 1)
assert(assert(player:auth_logout({})).revoked)
print("rotation=ok")
