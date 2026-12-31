-- Lua 5.4 closes both sockets on scope exit, including failed assertions.
local k = require("keldryon")
local port = assert(tonumber(os.getenv("PORT")))
local host <close> = assert(k.open_guest(port))
local peer <close> = assert(k.open_guest(port))
assert(host.id ~= peer.id)

assert(host:send({ op = "create" }))
local joined = assert(host:next())
assert(joined.event == "joined")
assert(peer:send({ op = "join", room = joined.room }))
local accepted = assert(peer:next())
assert(accepted.event == "joined" and accepted.room == joined.room)

assert(host:send({ op = "say", room = joined.room, text = "hello" }))
for _, guest in ipairs({ host, peer }) do
    local event = assert(guest:next())
    assert(event.event == "message" and event.from == host.id and event.text == "hello")
end
assert(peer:send({ op = "leave" }))
assert(assert(peer:next()).event == "left")
assert(peer:close())

-- Reconnecting obtains a fresh ticket and identity, with no room membership.
local fresh <close> = assert(k.open_guest(port))
assert(fresh.id ~= peer.id)
assert(fresh:send({ op = "say", room = joined.room, text = "new" }))
local rejected = assert(fresh:next())
assert(rejected.event == "error" and rejected.code == "not_member")
print("guest=ok")
