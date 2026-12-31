-- Synchronous RFC 6455 client for the local v1 relay. No background queue.
local wire = require("keldryon.wire")
local codec = require("keldryon.codec")
local mime = require("mime")
local rand = require("openssl.rand")
local digest = require("openssl.digest")

local commands = {
    create = { op = "string" }, leave = { op = "string" },
    join = { op = "string", room = "string" },
    say = { op = "string", room = "string", text = "string" },
}
local packets = {
    hello = { event = "string", id = "number" },
    joined = { event = "string", room = "string" },
    left = { event = "string" },
    message = { event = "string", room = "string", from = "number", text = "string" },
    error = { event = "string", code = "string" },
}
local rejections = {
    invalid_command = true, invalid_text = true, already_joined = true,
    no_room = true, not_member = true, room_full = true, room_limit = true, unavailable = true,
}

local function valid(condition)
    if not condition then wire.stop("invalid_response") end
end

local function code(value)
    return #value == 32 and value:match("^[a-f0-9]+$")
end

local function send(ws, opcode, data)
    local mask = assert(rand.bytes(4))
    local bytes = {}
    for i = 1, #data do
        bytes[i] = string.char(data:byte(i) ~ mask:byte((i - 1) % 4 + 1))
    end
    local length = #data < 126 and string.char(128 + #data) or "\xfe" .. string.pack(">I2", #data)
    ws:send(string.char(128 + opcode) .. length .. mask .. table.concat(bytes))
    return true
end

local function receive(ws, first)
    local fragments, total = {}, 0
    while true do
        first = first or ws:read(1):byte()
        local length = ws:read(1):byte()
        local final, opcode = first >= 128, first & 15
        valid(first & 0x70 == 0 and length < 128)
        if opcode >= 8 then
            valid(final and length <= 125 and opcode <= 10)
            local body = ws:read(length)
            if opcode == 8 then
                valid(length ~= 1 and utf8.len(body:sub(3)))
                local close = length > 0 and string.unpack(">I2", body)
                -- A peer may hang up before reading the acknowledgement.
                wire.try(send, ws, 8, body)
                wire.stop(close == 4001 and "session_expired" or "transport")
            elseif opcode == 9 then
                send(ws, 10, body)
            end
        else
            valid(opcode == (#fragments == 0 and 1 or 0))
            if length == 127 then wire.stop("overflow") end
            if length == 126 then
                length = string.unpack(">I2", ws:read(2))
                valid(length >= 126)
            end
            total = total + length
            if total > 8192 or #fragments >= 128 then wire.stop("overflow") end
            fragments[#fragments + 1] = ws:read(length)
            if final then break end
        end
        first = nil
    end
    local packet = codec.decode(table.concat(fragments))
    valid(type(packet) == "table" and codec.matches(packet, packets[packet.event]))
    local id = packet.id or packet.from
    valid(not id or id > 0 and math.tointeger(id))
    valid(not packet.room or code(packet.room))
    valid(not packet.code or rejections[packet.code])
    valid(not packet.text or #packet.text > 0 and #packet.text <= 1024)
    return packet
end

---@alias Keldryon.Command {op:"create"|"leave"}|{op:"join",room:string}|{op:"say",room:string,text:string}
---@alias Keldryon.Event {event:"joined",room:string}|{event:"left"}|{event:"message",room:string,from:integer,text:string}|{event:"error",code:string}
---@class Keldryon.Guest
---@field id integer
---@field send fun(self: Keldryon.Guest, command: Keldryon.Command): boolean?, Keldryon.Error?
---@field next fun(self: Keldryon.Guest): Keldryon.Event?, Keldryon.Error?
---@field close fun(self: Keldryon.Guest): boolean?, Keldryon.Error?
local function session(ws, id)
    local guest = { id = id }
    local stopped, room

    local function run(fn, ...)
        local result, err = wire.try(fn, ws, ...)
        if err then
            ws:close()
            stopped = err
        end
        return result, err
    end

    function guest:send(command)
        if stopped then return nil, stopped end
        local shape = type(command) == "table" and commands[rawget(command, "op")]
        local data = shape and codec.encode(command, shape, 4096)
        if not data then return nil, wire.failure("invalid_input") end
        ws.deadline = wire.deadline()
        return run(send, 1, data)
    end

    function guest:next()
        if stopped then return nil, stopped end
        return run(function(socket)
            -- Let the relay enforce its 60 s idle policy. Once the first byte
            -- arrives, every fragment shares a single short deadline.
            socket.deadline = wire.deadline(65)
            local first = socket:read(1):byte()
            socket.deadline = wire.deadline()
            local event = receive(socket, first)
            valid(event.event ~= "hello")
            if event.event == "joined" then room = event.room end
            if event.event == "left" then room = nil end
            if event.event == "message" then valid(event.room == room) end
            return event
        end)
    end

    function guest:close()
        if stopped then return true end
        stopped = wire.failure("closed")
        ws.deadline = wire.deadline(2)
        local ok, err = wire.try(send, ws, 8, string.pack(">I2", 1000))
        ws:close()
        return ok, err
    end

    return setmetatable(guest, { __close = guest.close })
end

local function greet(ws, fields, key)
    local salt = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
    local accept = mime.b64(digest.new("sha1"):final(key .. salt))
    valid((fields.upgrade or ""):lower() == "websocket")
    valid((fields.connection or ""):lower() == "upgrade")
    valid(fields["sec-websocket-accept"] == accept)
    valid(not fields["sec-websocket-extensions"] and not fields["sec-websocket-protocol"])
    local hello = receive(ws)
    valid(hello.event == "hello")
    return session(ws, hello.id)
end

local function connect(port)
    if not wire.port(port) then wire.stop("invalid_port") end
    local deadline = wire.deadline()
    local status, ticket = wire.exchange(port, deadline, "/v1/guest", nil, "")
    if status == 429 and ticket == "ticket_limit" then wire.stop("ticket_limit", status) end
    if status == 503 and ticket == "unavailable" then wire.stop("unavailable", status) end
    valid(status == 201 and code(ticket))

    local key = mime.b64(assert(rand.bytes(16)))
    local result, fields, ws = wire.exchange(port, deadline, "/v1/ws", ticket, nil, key)
    if result == 401 and fields == "invalid_ticket" then wire.stop("invalid_ticket", result) end
    valid(result == 101)
    local guest, err = wire.try(greet, ws, fields, key)
    if err then
        ws:close()
        error(err, 0)
    end
    return guest
end

return {
    open = function(port) return wire.try(connect, port) end,
}
