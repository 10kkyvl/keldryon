-- Synchronous RFC 6455 client for the local relay. No background queue.
local wire = require("keldryon.wire")
local codec = require("keldryon.codec")
local websocket = require("keldryon.websocket")
local send = websocket.send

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
local sequenced = { op = "string", room = "string", text = "string", seq = "number" }
local recoverable = {
    hello = packets.hello, left = packets.left, error = packets.error,
    joined = { event = "string", room = "string", resume = "string", cursor = "number", next = "number" },
    resumed = { event = "string", id = "number", room = "string", resume = "string",
        cursor = "number", next = "number", gap = "boolean" },
    message = { event = "string", room = "string", from = "number", text = "string",
        cursor = "number", seq = "number" },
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

local function positive(n)
    return type(n) == "number" and math.tointeger(n) and n > 0
end

local function receive(ws, v2, first)
    local packet = websocket.receive(ws, v2, first)
    local shapes = v2 and recoverable or packets
    valid(type(packet) == "table" and codec.matches(packet, shapes[packet.event]))
    local id = packet.id or packet.from
    valid(not id or positive(id))
    valid(not packet.resume or code(packet.resume))
    valid(not packet.cursor or positive(packet.cursor) or (packet.cursor == 0 and not packet.seq))
    valid(not packet.next or positive(packet.next) and (packet.event ~= "joined" or packet.next == 1))
    valid(not packet.seq or positive(packet.seq))
    valid(not packet.room or code(packet.room))
    valid(not packet.code or rejections[packet.code] or v2 and packet.code == "invalid_sequence")
    valid(not packet.text or #packet.text > 0 and #packet.text <= 1024)
    return packet
end

local connect

---@alias Keldryon.RecoverableCommand {op:"create"|"leave"}|{op:"join",room:string}|{op:"say",room:string,text:string,seq:integer}
---@alias Keldryon.RecoverableEvent {event:"joined",room:string,cursor:integer,next:integer}|{event:"left"}|{event:"message",room:string,from:integer,text:string,seq:integer,cursor:integer}|{event:"error",code:string}
---@class Keldryon.RecoverableGuest
---@field id integer
---@field cursor integer
---@field gap boolean
---@field next_sequence integer
---@field send fun(self: Keldryon.RecoverableGuest, command: Keldryon.RecoverableCommand): boolean?, Keldryon.Error?
---@field next fun(self: Keldryon.RecoverableGuest): Keldryon.RecoverableEvent?, Keldryon.Error?
---@field close fun(self: Keldryon.RecoverableGuest): boolean?, Keldryon.Error?
---@field resume fun(self: Keldryon.RecoverableGuest): Keldryon.RecoverableGuest?, Keldryon.Error?

---@alias Keldryon.Command {op:"create"|"leave"}|{op:"join",room:string}|{op:"say",room:string,text:string}
---@alias Keldryon.Event {event:"joined",room:string}|{event:"left"}|{event:"message",room:string,from:integer,text:string}|{event:"error",code:string}
---@class Keldryon.Guest
---@field id integer
---@field send fun(self: Keldryon.Guest, command: Keldryon.Command): boolean?, Keldryon.Error?
---@field next fun(self: Keldryon.Guest): Keldryon.Event?, Keldryon.Error?
---@field close fun(self: Keldryon.Guest): boolean?, Keldryon.Error?
local function session(ws, port, v2, hello, prior)
    local id = hello.id
    local guest = { id = id }
    local stopped, room, proof
    local cursor, sequence = 0, 1

    local function progress()
        guest.cursor, guest.next_sequence = cursor, sequence
    end

    if v2 then
        guest.gap = hello.gap or false
        if prior then
            room, proof = hello.room, hello.resume
            cursor = hello.gap and hello.cursor or prior.cursor
            sequence = hello.next
        end
        progress()

        function guest:resume()
            if not proof then return nil, wire.failure("invalid_resume") end
            if not stopped then return nil, wire.failure("busy") end
            local seat = { id = id, room = room, proof = proof, cursor = cursor, sequence = sequence }
            local fresh, err = wire.try(connect, port, true, seat)
            if fresh then proof = nil end
            return fresh, err
        end
    end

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
        if v2 and shape == commands.say then
            if not positive(rawget(command, "seq")) then return nil, wire.failure("invalid_input") end
            shape = sequenced
        end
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
            local event = receive(socket, v2, first)
            valid(event.event ~= "hello" and event.event ~= "resumed")
            if event.event == "joined" then
                valid(not room)
                room = event.room
                if v2 then
                    guest.gap = false
                    proof, event.resume = event.resume, nil
                    cursor, sequence = event.cursor, event.next
                end
            elseif event.event == "left" then
                if v2 then guest.gap = false end
                room, proof, cursor, sequence = nil, nil, 0, 1
            elseif event.event == "message" then
                valid(event.room == room)
                if v2 then
                    valid(event.cursor == cursor + 1)
                    cursor = event.cursor
                    -- Replayed echoes can predate the sequence in the greeting.
                    if event.from == id then sequence = math.max(sequence, event.seq + 1) end
                end
            end
            if v2 then progress() end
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

local function greet(ws, fields, key, port, v2, prior)
    websocket.verify(fields, key)
    local hello = receive(ws, v2)
    if prior then
        valid(hello.event == "resumed" and hello.id == prior.id and hello.room == prior.room)
        valid(hello.resume ~= prior.proof and hello.cursor >= prior.cursor and hello.next >= prior.sequence)
    else
        valid(hello.event == "hello")
    end
    return session(ws, port, v2, hello, prior)
end

local function issue(port, deadline)
    local status, ticket = wire.exchange(port, deadline, "/v1/guest", nil, "")
    if status == 429 and ticket == "rate_limited" then wire.stop("rate_limited", status) end
    if status == 429 and ticket == "ticket_limit" then wire.stop("ticket_limit", status) end
    if status == 503 and ticket == "unavailable" then wire.stop("unavailable", status) end
    valid(status == 201 and code(ticket))
    return ticket
end

connect = function(port, v2, prior)
    if not wire.destination(port) then wire.stop("invalid_port") end
    local deadline = wire.deadline()
    local ticket = prior and prior.proof or issue(port, deadline)
    local key = websocket.key()
    local path = v2 and "/v2/ws" or "/v1/ws"
    local result, fields, ws = wire.exchange(port, deadline, path, ticket, nil, key, prior and prior.cursor)
    if result == 429 and fields == "rate_limited" then wire.stop("rate_limited", result) end
    if prior then
        local errors = { [401] = "invalid_resume", [409] = "still_connected",
            [400] = "invalid_cursor", [503] = "unavailable" }
        if errors[result] and fields == errors[result] then wire.stop(errors[result], result) end
    elseif result == 401 and fields == "invalid_ticket" then
        wire.stop("invalid_ticket", result)
    end
    valid(result == 101)
    local guest, err = wire.try(greet, ws, fields, key, port, v2, prior)
    if err then
        ws:close()
        error(err, 0)
    end
    return guest
end

return {
    open = function(port) return wire.try(connect, port, false) end,
    open_recoverable = function(port) return wire.try(connect, port, true) end,
}
