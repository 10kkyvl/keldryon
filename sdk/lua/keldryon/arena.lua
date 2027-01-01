local wire = require("keldryon.wire")
local codec = require("keldryon.codec")
local ws = require("keldryon.websocket")

local state = {
    event = "string", match_id = "number", ticks = "number", positions = {"number"},
    terminal = "boolean", winner_id = "number?", ["inputs?"] = {"number"},
}
local active_state = {
    inputs = {"number"}, seat = "number", ready = "boolean", epoch = "number",
    mode = "string", accepted = {"number"}, held = {"boolean"},
}
for key, value in pairs(state) do
    if key ~= "inputs?" then active_state[key] = value end
end

local function index(n, max)
    return type(n) == "number" and math.tointeger(n) and n >= 0 and n <= max
end

local function valid(s, match, active, tick)
    if not codec.matches(s, active and active_state or state)
        or s.event ~= "state" or s.match_id ~= match or not index(s.ticks, 240)
        or #s.positions ~= 2 then return false end
    local x, y = s.positions[1], s.positions[2]
    local reached = x == 10 or y == 10
    local limit = active and s.mode == "fixed" and s.ticks == 240
    if not index(x, math.min(10, s.ticks)) or not index(y, math.min(10, s.ticks))
        or s.terminal ~= (reached or limit) then return false end
    if reached and x ~= y then
        if not index(s.winner_id, 9007199254740991) or s.winner_id == 0 then return false end
    elseif s.winner_id ~= codec.null then return false end
    if (s.inputs ~= nil) ~= (active or s.terminal) then return false end
    if s.inputs then
        if #s.inputs ~= s.ticks then return false end
        for _, mask in ipairs(s.inputs) do
            if not index(mask, 3) then return false end
            x, y = x - (mask & 1), y - (mask >> 1)
        end
        if x ~= 0 or y ~= 0 then return false end
    end
    if not active then return s.ticks == tick + 1 end
    return s.ticks >= tick and index(s.seat, 1) and math.tointeger(s.epoch) and s.epoch > 0
        and (s.mode == "turn" or s.mode == "fixed") and #s.held == 2 and #s.accepted == 2
        and index(s.accepted[1], 512) and index(s.accepted[2], 512)
end

---@class Keldryon.Arena
---@field send fun(self: Keldryon.Arena, run: boolean, seq?: integer): boolean?, Keldryon.Error?
---@field next fun(self: Keldryon.Arena): table?, Keldryon.Error?
---@field close fun(self: Keldryon.Arena)
local function session(socket, match, active)
    local arena, stopped, tick = {}, nil, -1

    local function stop(err)
        socket:close()
        stopped = err
        return nil, err
    end

    function arena:close()
        if not stopped then stop(wire.failure("cancelled")) end
    end

    function arena:send(run, seq)
        if stopped then return nil, stopped end
        if type(run) ~= "boolean" or active ~= (seq ~= nil)
            or active and (not index(seq, 512) or seq == 0) then
            return nil, wire.failure("invalid_input")
        end
        local data = codec.encode({run = run, seq = seq}, {run = "boolean", ["seq?"] = "number"}, 128)
        socket.deadline = wire.deadline()
        local ok, err = wire.try(ws.send, socket, 1, data)
        if err then return stop(err) end
        return ok
    end

    function arena:next()
        if stopped then return nil, stopped end
        socket.deadline = wire.deadline(30)
        local s, err = wire.try(ws.receive, socket, false)
        if err then return stop(err) end
        if not valid(s, match, active, tick) then return stop(wire.failure("invalid_response")) end
        tick = s.ticks
        if s.terminal then stop(wire.failure("closed")) end
        return s
    end

    return setmetatable(arena, {__close = arena.close})
end

local function connect(port, token, match, active)
    if not wire.destination(port) then wire.stop("invalid_port") end
    if not index(match, 9007199254740991) or match == 0 then wire.stop("invalid_input") end
    if type(token) ~= "string" or #token ~= (active and 64 or 32)
        or not token:match("^[a-f0-9]+$") then wire.stop("invalid_credentials") end
    local key = ws.key()
    local status, fields, socket = wire.exchange(port, wire.deadline(), "/arena", token, nil,
        key, nil, active and match)
    if status ~= 101 then
        local errors = {
            [400] = "invalid_input", [401] = active and "unauthorized" or "invalid_ticket",
            [404] = "not_found", [409] = "conflict", [410] = "expired",
            [429] = "rate_limited", [503] = "unavailable",
        }
        wire.stop(errors[status] or "transport", status)
    end
    local _, err = wire.try(ws.verify, fields, key)
    if err then socket:close() error(err, 0) end
    return session(socket, match, active)
end

return {open = function(...) return wire.try(connect, ...) end}
