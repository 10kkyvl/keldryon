local k = require("keldryon")
local token = assert(io.read("l"))
local port = tonumber(os.getenv("PORT"))
local player = assert(k.player(port, token))
local id = tonumber(os.getenv("MATCH_ID"))
local key = {match_id = id}
local run = os.getenv("RUN") == "1"

local function open()
    if os.getenv("ACTIVE") == "1" then
        return k.open_active_arena(port, token, id)
    end
    local ports = {["local"] = tonumber(os.getenv("ARENA_PORT"))}
    local ticket = assert(player:arena_ticket(key))
    return k.open_arena(id, ticket, ports)
end

local arena <close> = assert(open())
while true do
    local state = assert(arena:next())
    if state.terminal then
        local pair = assert(player:match_get(key))
        assert(state.winner_id == pair.first_id and state.positions[1] == 10 and state.positions[2] == 0)
        break
    end
    if state.accepted then
        local seq = state.accepted[state.seat + 1] + 1
        if state.ready and (seq == 1 or state.mode == "turn" and run) then
            assert(arena:send(run, seq))
        end
    elseif state.ticks == 0 then
        assert(arena:send(run))
    end
end
print("arena=ok")
