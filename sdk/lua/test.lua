-- Run in a fresh Lua process. Only the socket and time source are simulated.
local socket = require("socket")
local json = require("dkjson")
local mime = require("mime")
local digest = require("openssl.digest")
local k = require("keldryon")

local token, key = ("a"):rep(64), ("b"):rep(32)
local old, proposed = ("c"):rep(64), ("d"):rep(64)
local ticket, room = ("e"):rep(32), ("f"):rep(32)
local requests, replies, sockets, clock = {}, {}, {}, 0
socket.gettime = function() return clock end

local function enqueue(reply)
    replies[#replies + 1] = reply
end

local function reply(status, body)
    if type(body) == "table" then body = json.encode(body) end
    enqueue(("HTTP/1.1 %d Status\r\nContent-Length: %d\r\n\r\n%s"):format(status, #body, body))
end

socket.tcp4 = function()
    local s = { sent = {}, closed = false }
    sockets[#sockets + 1] = s
    function s:connect(host, port)
        assert(host == "127.0.0.1" and port == 12345)
        return true
    end
    function s:settimeout(seconds, kind)
        assert(seconds > 0 and (seconds <= 6 or seconds == 65) and kind == "t")
        self.timeout = seconds
        return true
    end
    function s:send(bytes)
        assert(not self.closed and self.timeout <= 6)
        if not self.input then
            requests[#requests + 1] = bytes
            local response = assert(table.remove(replies, 1))
            self.input = type(response) == "function" and response(bytes) or response
            self.pos = 1
        else
            self.sent[#self.sent + 1] = bytes
        end
        return #bytes
    end
    function s:receive(size)
        assert(not self.closed)
        clock = clock + (self.delays and self.delays[self.pos] or 0)
        local bytes = self.input:sub(self.pos, self.pos + size - 1)
        self.pos = self.pos + size
        if #bytes < size then return nil, "closed" end
        return bytes
    end
    function s:close() self.closed = true end
    return s
end

local function fails(status, code, result, err)
    assert(result == nil and err and err.status == status and err.code == code)
    assert(tostring(err) == ("Keldryon (%d, %s)"):format(status, code))
end

local public = assert(k.public(12345))
local admin = assert(k.admin(12345, key))
local player = assert(k.player(12345, token))
local server = assert(k.server(12345, "arena_" .. token))
local clients = { public = public, admin = admin, player = player, server = server }
for name, spec in pairs(require("keldryon.operations")) do
    for role, client in pairs(clients) do
        assert((type(client[name:gsub("%.", "_")]) == "function") == (role == spec.role))
    end
end
for _, origin in ipairs({
    "http://localhost", "wss://localhost", "https://", "https://x/", "https://user@x",
    "https://x?q", "https://x#f", "https://x:0", "https://x:65536", "https://x:0443",
    "https://-x", "https://x..y", "https://127.1", "https://0x7f000001",
    "https://0177.0.0.1", "https://[::1]",
}) do
    fails(0, "invalid_origin", k.https(origin))
end
fails(0, "invalid_ca", k.https("https://example.invalid:443"))
fails(0, "invalid_origin", k.routed_move_https({ a = 12345 }, "a", token, {}))
fails(0, "invalid_origin", k.open_arena_https(1, { server = "a", ticket = ticket }, { a = {} }))
fails(0, "invalid_port", k.public("12345/path"))
fails(0, "invalid_port", k.open_guest(65536))
fails(0, "invalid_credentials", k.player(12345, key))
fails(0, "invalid_credentials", k.server(12345, token))
fails(0, "invalid_credentials", k.admin(12345, key .. "\n"))
fails(0, "invalid_operation", player:call("admin.players", {}))
fails(0, "invalid_operation", public:call("auth.me", {}))
fails(0, "invalid_operation", admin:call("../admin.players", {}))
fails(0, "invalid_operation", server:call("auth.logout", {}))
fails(0, "invalid_input", player:auth_me({ id = 1 }))
fails(0, "invalid_input", player:party_leave({ party_id = 1, successor_id = k.null }))
fails(0, "invalid_input", player:object_get_many({ owner_id = 1, names = { "one", 2 } }))
fails(0, "invalid_input", admin:admin_identity_proof({ purpose = "login", subject = "s" }))
fails(0, "invalid_input", player:object_batch({ request_id = "x", puts = { { owner_id = 1 } } }))
local cycle = {}
cycle[1] = cycle
for _, value in ipairs({
    0 / 0, math.huge, math.mininteger, 9007199254740992, "\xff", cycle,
    { [2] = 1 }, { "item", k = false }, ("a"):rep(16384), function() end,
    setmetatable({}, { __tojson = function() return "[]" end }),
}) do
    fails(0, "invalid_input", player:profile_put({ owner_id = 1, version = 0, data = { value } }))
end
assert(#sockets == 0)

reply(200, { name = "sample", id = 1, token = token })
assert(public:auth_login({ name = "sample", secret = old }))
assert(not requests[1]:find("Authorization"))
reply(200, '{"players":[],"next":null}')
assert(assert(admin:admin_players({})).next == k.null)
assert(requests[2]:find("Authorization: Bearer " .. key, 1, true))
reply(200, { started = true })
assert(assert(server:server_started({ match_id = 1 })).started)
assert(requests[3]:find("Authorization: Bearer arena_" .. token, 1, true))
reply(200, '{"request_id":"1234567890abcdef1234567890abcdef","versions":[12]}')
local batch = assert(player:object_batch({
    request_id = "1234567890abcdef1234567890abcdef", deletes = {},
    puts = { { owner_id = 1, version = 0, name = "a", data = { n = 3 }, public_read = false } },
}))
assert(batch.versions[1] == 12 and requests[4]:find('"deletes":[]', 1, true))
assert(requests[4]:find('"data":{"n":3}', 1, true))
assert(requests[4]:find("Authorization: Bearer " .. token, 1, true))
reply(200, { provider = "studio", proof = "proof", expires_at = 15 })
assert(admin:admin_identity_proof({ purpose = "login", subject = "s", target_id = k.null }))
assert(requests[5]:find('"target_id":null', 1, true))
reply(200, '{"owner_id":1,"version":2,"data":{"items":[[],{},null,-9007199254740991,0.125]}}')
local profile = assert(player:profile_get({ owner_id = 1 }))
assert(profile.data.items[4] == -9007199254740991 and profile.data.items[5] == 0.125)
reply(409, { error = "conflict" })
fails(409, "conflict", player:profile_put(profile))
assert(requests[7]:find('[[],{},null,-9007199254740991,0.125]', 1, true))
for _, raw in ipairs({
    '{"players":{},"next":null}', '{"players":[],"next":0,"extra":1}',
    '{"players":[{"id":1}],"next":null}', '{"players":[],"next":null,}',
    '{"players":[] "next":null}', '{"players":[],"next":0,"next":null}',
    '{"players":[],"next":1e400}', '{"players":[],"next":9007199254740992}',
    '{"players":[],"next":null}x', token,
}) do
    reply(200, raw)
    fails(200, "invalid_response", admin:admin_players({}))
end
reply(500, { error = token })
fails(500, "invalid_response", admin:admin_players({}))
enqueue("HTTP/1.1 200 OK\r\nContent-Length: 4194305\r\n\r\n")
fails(200, "invalid_response", player:auth_me({}))
enqueue("HTTP/1.1 200 OK\r\nX: " .. ("a"):rep(16384))
fails(200, "invalid_response", player:auth_me({}))
enqueue("HTTP/1.1 307 Redirect\r\nLocation: /other\r\n\r\n")
fails(0, "transport", player:auth_me({}))
local before = #sockets
enqueue("HTTP/1.1 200 OK\r\nContent-Length: 64\r\n\r\n{")
fails(200, "transport", player:profile_delete({ owner_id = 1, version = 1 }))
assert(#sockets == before + 1)
enqueue(function() clock = clock + 7 return "" end)
fails(0, "timeout", player:auth_me({}))

-- Never confirm before durable storage. Resume the exact proposal after loss.
local current = { id = 1, name = "sample", token = token, secret = old }
local proposal = { id = 1, name = "sample", secret = proposed, expires_at = 60 }
local login = { id = 1, name = "sample", token = ("e"):rep(64) }
local saved
local function save(value) saved = value return true end
reply(200, proposal)
fails(0, "storage", k.rotate_secret(12345, current, function() error(old) end))
reply(200, proposal)
enqueue("")
fails(0, "transport", k.rotate_secret(12345, current, save))
assert(saved.secret == old and saved.next == proposed and saved.token == token)
local pending = saved
reply(401, { error = "unauthorized" })
reply(200, login)
assert(assert(k.resume_rotation(12345, pending, save)).changed)
assert(saved.secret == proposed and saved.token == login.token and saved.next == nil)
reply(401, { error = "unauthorized" })
reply(401, { error = "unauthorized" })
reply(200, login)
assert(not assert(k.resume_rotation(12345, pending, save)).changed)
assert(saved.secret == old and requests[#requests]:find(old, 1, true))
reply(200, proposal)
reply(200, login)
assert(assert(k.rotate_secret(12345, current, save)).changed)
assert(saved.secret == proposed)

local function frame(op, data)
    if #data >= 126 then return string.char(op, 126) .. string.pack(">I2", #data) .. data end
    return string.char(op, #data) .. data
end
local hello = frame(129, '{"event":"hello","id":1}')
local function upgrade(frames, bad, hello_delay, v2, prior, after)
    if not prior then reply(201, ticket) end
    enqueue(function(request)
        local path = v2 and "/v2/ws" or "/v1/ws"
        assert(request:find("GET " .. path .. " HTTP/1.1\r\n", 1, true))
        if prior then
            assert(request:find("Authorization: Resume " .. prior .. "\r\n", 1, true))
            assert(request:find("X-Keldryon-After: " .. after .. "\r\n", 1, true))
            assert(not request:find("Bearer"))
        else
            assert(request:find("Authorization: Bearer " .. ticket, 1, true))
            assert(not request:find("X-Keldryon-After", 1, true))
        end
        local nonce = request:match("Sec%-WebSocket%-Key: ([^\r]+)")
        local hash = digest.new("sha1"):final(nonce .. "258EAFA5-E914-47DA-95CA-C5AB0DC85B11")
        local headers = "HTTP/1.1 101 OK\r\nConnection: upgrade\r\nUpgrade: websocket\r\n"
            .. "Sec-WebSocket-Accept: " .. (bad or mime.b64(hash)) .. "\r\n\r\n"
        sockets[#sockets].delays = { [#headers + 1] = hello_delay }
        return headers .. frames
    end)
end
reply(429, "ticket_limit")
fails(429, "ticket_limit", k.open_guest(12345))
reply(201, ticket)
reply(401, "invalid_ticket")
fails(401, "invalid_ticket", k.open_guest(12345))
upgrade(hello, "wrong")
fails(0, "invalid_response", k.open_guest(12345))
upgrade(hello, nil, 7)
fails(0, "timeout", k.open_guest(12345))
upgrade(frame(129, '{"event":"left"}'))
fails(0, "invalid_response", k.open_guest(12345))
local joined = frame(129, json.encode({ event = "joined", room = room }))
local message = frame(129, json.encode({ event = "message", room = room, from = 1, text = "hi" }))
upgrade(hello .. joined .. message .. frame(1, '{"event":') .. frame(137, "ping")
    .. frame(128, '"left"}') .. message)
local guest = assert(k.open_guest(12345))
fails(0, "invalid_input", guest:send({ op = "say", from = 1, room = room, text = "hi" }))
assert(guest:send({ op = "create" }))
assert(assert(guest:next()).room == room)
-- A normal pause must not terminate a room. Advance only the fake clock.
local ws = sockets[#sockets]
ws.delays = { [ws.pos] = 59 }
assert(assert(guest:next()).text == "hi")
assert(assert(guest:next()).event == "left")
local sent = sockets[#sockets].sent
assert(#sent == 2 and sent[1]:byte(2) >= 128 and sent[2]:byte() == 138)
fails(0, "invalid_response", guest:next())
assert(guest:close())
-- Once a frame starts, its remainder has a short, terminal timeout.
upgrade(hello .. joined .. message)
guest = assert(k.open_guest(12345))
ws = sockets[#sockets]
ws.delays = { [ws.pos + 1] = 7 }
fails(0, "timeout", guest:next())
assert(ws.closed)
local position = ws.pos
fails(0, "timeout", guest:next())
assert(ws.pos == position)
upgrade(hello .. frame(136, string.pack(">I2", 4001)))
guest = assert(k.open_guest(12345))
fails(0, "session_expired", guest:next())
upgrade(hello .. "\x81\x7e\x20\x01")
guest = assert(k.open_guest(12345))
fails(0, "overflow", guest:next())
upgrade(hello)
guest = assert(k.open_guest(12345))
assert(guest:close() and guest:close())
fails(0, "closed", guest:send({ op = "leave" }))
-- V2 keeps the proof in the socket wrapper, never in an application event.
local proof, rotated = ("a"):rep(32), ("c"):rep(32)
local function packet(fields) return frame(129, json.encode(fields)) end
local seat = packet({ event = "joined", room = room, resume = proof, cursor = 4, next = 1 })
local function resumed(secret, id, head)
    return packet({ event = "resumed", id = id, room = room, resume = secret, cursor = head, next = 3, gap = false })
end
upgrade(hello .. seat)
guest = assert(k.open_guest(12345))
assert(not guest.resume)
fails(0, "invalid_input", guest:send({ op = "say", room = room, text = "ok", seq = 1 }))
fails(0, "invalid_response", guest:next())
upgrade(hello .. joined, nil, nil, true)
guest = assert(k.open_recoverable_guest(12345))
fails(0, "invalid_response", guest:next())
upgrade(hello .. seat, nil, nil, true)
guest = assert(k.open_recoverable_guest(12345))
fails(0, "invalid_resume", guest:resume())
local accepted = assert(guest:next())
assert(accepted.cursor == 4 and not accepted.resume and not guest.proof and guest.next_sequence == 1)
fails(0, "busy", guest:resume())
fails(0, "invalid_input", guest:send({ op = "say", room = room, text = "hi" }))
for _, seq in ipairs({ 0, 1.5, -1, "1", 9007199254740992 }) do
    fails(0, "invalid_input", guest:send({ op = "say", room = room, text = "hi", seq = seq }))
end
assert(#sockets[#sockets].sent == 0)
fails(0, "transport", guest:next())
for status, code in pairs({ [400] = "invalid_cursor", [401] = "invalid_resume",
    [409] = "still_connected", [503] = "unavailable" }) do
    reply(status, code)
    fails(status, code, guest:resume())
end
for _, wrong in ipairs({ hello, resumed(proof, 1, 5), resumed(rotated, 2, 5), resumed(rotated, 1, 3) }) do
    upgrade(wrong, nil, nil, true, proof, 4)
    fails(0, "invalid_response", guest:resume())
end
local function echo(cursor, seq)
    return packet({ event = "message", room = room, from = 1, text = "ok", cursor = cursor, seq = seq })
end
upgrade(resumed(rotated, 1, 6) .. echo(5, 1) .. echo(6, 2), nil, nil, true, proof, 4)
local restored = assert(guest:resume())
fails(0, "invalid_resume", guest:resume())
assert(restored.id == 1 and restored.cursor == 4 and restored.next_sequence == 3)
assert(assert(restored:next()).cursor == 5 and restored.next_sequence == 3)
-- The unread echo must be requested again after the next disconnect.
assert(restored:close())
upgrade(resumed(proof, 1, 6) .. echo(6, 2) .. echo(8, 3), nil, nil, true, rotated, 5)
local replayed = assert(restored:resume())
assert(assert(replayed:next()).cursor == 6 and replayed.next_sequence == 3)
fails(0, "invalid_response", replayed:next())
assert(replayed.cursor == 6)
assert(#replies == 0)
for _, s in ipairs(sockets) do assert(s.closed) end
print("lua=ok")
