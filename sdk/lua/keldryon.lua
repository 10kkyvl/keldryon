local wire = require("keldryon.wire")
local codec = require("keldryon.codec")
local operations = require("keldryon.operations")
local k = { null = codec.null, array = codec.array }

local codes = {
    invalid_input = true, unauthorized = true, forbidden = true, admin_disabled = true,
    not_found = true, ticket_expired = true, conflict = true, object_limit = true, too_large = true,
    json_required = true, rate_limited = true, not_owner = true, region_unavailable = true,
    capacity_full = true, budget_exceeded = true, queue_full = true,
    database_disabled = true, unavailable = true,
}

local function rpc(port, token, name, spec, input, deadline)
    local body = codec.encode(input, spec.input, 16384)
    if not body then wire.stop("invalid_input") end
    local status, raw = wire.exchange(port, deadline or wire.deadline(), "/v1/rpc/" .. name, token, body)
    local result = codec.decode(raw)
    if status == 200 and codec.matches(result, spec.output) then return result end
    if status >= 400 and status < 600 and codec.matches(result, { error = "string" })
        and codes[result.error] then
        wire.stop(result.error, status)
    end
    wire.stop("invalid_response", status)
end

local function hex(value)
    return type(value) == "string" and #value == 64 and value:match("^[0-9a-f]+$")
end

local function valid(role, token)
    if role == "public" then return token == nil end
    if type(token) ~= "string" then return false end
    if role == "player" then return hex(token) end
    if role == "server" then return #token == 70 and hex(token:match("^arena_(.+)$")) end
    return #token >= 32 and #token <= 128 and token:match("^[A-Za-z0-9_%-]+$")
end

---@class Keldryon.Client
---@field call fun(self: Keldryon.Client, name: string, input: table): table?, Keldryon.Error?
local function client(port, role, token, deadline)
    if not wire.destination(port) then return nil, wire.failure("invalid_port") end
    if (role == "admin" or role == "server") and not wire.port(port) then
        return nil, wire.failure("invalid_operation")
    end
    if not valid(role, token) then return nil, wire.failure("invalid_credentials") end

    -- Keep the bearer, destination and role out of the public table.
    local result = {}
    function result:call(name, input)
        local spec = operations[name]
        if not spec or spec.role ~= role then return nil, wire.failure("invalid_operation") end
        return wire.try(rpc, port, token, name, spec, input, deadline)
    end
    for name, spec in pairs(operations) do
        if spec.role == role then
            result[name:gsub("%.", "_")] = function(self, input)
                return self:call(name, input)
            end
        end
    end
    return result
end

---Use the returned handle instead of a port for HTTPS and WSS.
---@param origin string
---@param ca_file string Path to a trusted PEM CA bundle.
function k.https(origin, ca_file)
    return wire.try(wire.https, origin, ca_file)
end

---@return Keldryon.Public?, Keldryon.Error?
function k.public(port)
    return client(port, "public")
end

---@return Keldryon.Player?, Keldryon.Error?
function k.player(port, token)
    return client(port, "player", token)
end

---@return Keldryon.Admin?, Keldryon.Error?
function k.admin(port, key)
    return client(port, "admin", key)
end

---@return Keldryon.Server?, Keldryon.Error?
function k.server(port, token)
    return client(port, "server", token)
end

---@class Keldryon.Pending: Keldryon.auth_register.Output
---@field next string
---@field expires_at number
---@alias Keldryon.Save fun(record: Keldryon.auth_register.Output|Keldryon.Pending): boolean
---@class Keldryon.Rotation
---@field credentials Keldryon.auth_register.Output
---@field changed boolean

local function persist(save, record)
    local copy = {}
    for key, value in pairs(record) do copy[key] = value end
    local ok, saved = pcall(save, copy)
    if not ok or saved ~= true then wire.stop("storage") end
end

local function verify(current, session)
    if current.id ~= session.id or current.name ~= session.name or not hex(session.token) then
        wire.stop("invalid_response", 200)
    end
end

local function denied(err)
    return err and err.status == 401 and err.code == "unauthorized"
end

local function rotate(port, record, save, resume)
    local schema = resume and {
        id = "number", name = "string", token = "string", secret = "string",
        next = "string", expires_at = "number",
    } or operations["auth.register"].output
    if type(save) ~= "function" or not codec.matches(record, schema)
        or not hex(record.secret) or (resume and not hex(record.next)) then
        wire.stop("invalid_input")
    end
    local id, name, token, secret, proposal = record.id, record.name, record.token, record.secret, record.next
    local player = assert(k.player(port, token))
    if not resume then
        local reply = assert(player:auth_rotate_begin({ secret = secret }))
        if reply.id ~= id or reply.name ~= name or not hex(reply.secret) then
            wire.stop("invalid_response", 200)
        end
        proposal = reply.secret
        persist(save, {
            id = id, name = name, token = token, secret = secret,
            next = proposal, expires_at = reply.expires_at,
        })
    end
    -- A previous confirmation may already have retired the initiating token.
    -- Only a definite denial permits trying the saved login secrets.
    local session, err = player:auth_rotate_confirm({ secret = proposal })
    local changed = true
    if denied(err) then
        local public = assert(k.public(port))
        session, err = public:auth_login({ name = name, secret = proposal })
        if denied(err) then
            session, err = public:auth_login({ name = name, secret = secret })
            changed = false
        end
    end
    verify({ id = id, name = name }, assert(session, err))
    local final = { id = id, name = name, token = session.token, secret = changed and proposal or secret }
    persist(save, final)
    return { credentials = final, changed = changed }
end

---Save must return true only after atomic, durable replacement of the private record.
---@param current Keldryon.auth_register.Output
---@param save Keldryon.Save
---@return Keldryon.Rotation?, Keldryon.Error?
function k.rotate_secret(port, current, save)
    return wire.try(rotate, port, current, save, false)
end

---@param pending Keldryon.Pending
---@param save Keldryon.Save
---@return Keldryon.Rotation?, Keldryon.Error?
function k.resume_rotation(port, pending, save)
    return wire.try(rotate, port, pending, save, true)
end

---@return Keldryon.Guest?, Keldryon.Error?
function k.open_guest(port)
    return require("keldryon.guest").open(port)
end

---@return Keldryon.RecoverableGuest?, Keldryon.Error?
function k.open_recoverable_guest(port)
    return require("keldryon.guest").open_recoverable(port)
end

---@return Keldryon.Arena?, Keldryon.Error?
function k.open_arena(match_id, ticket, ports)
    if type(ticket) ~= "table" or type(ports) ~= "table" then return nil, wire.failure("invalid_input") end
    local port = rawget(ports, rawget(ticket, "server"))
    if port == nil then return nil, wire.failure("unknown_server") end
    for _, value in next, ports do
        if not wire.port(value) then return nil, wire.failure("invalid_port") end
    end
    return require("keldryon.arena").open(port, rawget(ticket, "ticket"), match_id, false)
end

---@return Keldryon.Arena?, Keldryon.Error?
function k.open_active_arena(port, token, match_id)
    return require("keldryon.arena").open(port, token, match_id, true)
end

function k.open_arena_https(match_id, ticket, nodes)
    local _, err = wire.try(wire.trusted, nodes)
    if err then return nil, err end
    if type(ticket) ~= "table" then return nil, wire.failure("invalid_input") end
    local dest = rawget(nodes, rawget(ticket, "server"))
    if not dest then return nil, wire.failure("unknown_server") end
    return require("keldryon.arena").open(dest, rawget(ticket, "ticket"), match_id, false)
end

local function move_https(nodes, entry, token, move)
    wire.trusted(nodes)
    if not codec.matches(move, operations["match.move"].input) then wire.stop("invalid_input") end
    local seen, deadline = {}, wire.deadline()
    local function player(id)
        local dest = rawget(nodes, id)
        if not dest then wire.stop("unknown_node") end
        return assert(client(dest, "player", token, deadline))
    end
    local node, key = entry, { match_id = move.match_id }
    for _ = 1, 6 do
        local current = player(node)
        if seen[node] then wire.stop("route_loop") end
        seen[node] = true
        local route = assert(current:match_route(key))
        if route.node ~= node then wire.stop("unknown_node") end
        if route.owner == k.null or route.owner == node then
            local reply, err = current:match_move(move)
            if reply then
                if reply.match_id ~= key.match_id or reply.version ~= move.version + 1 then
                    wire.stop("invalid_response")
                end
                return { snapshot = reply, source = "reply" }
            end
            if err.code ~= "transport" and err.code ~= "timeout" and err.code ~= "unavailable" then
                error(err, 0)
            end
            local snapshot = assert(player(entry):match_get(key))
            if snapshot.match_id ~= key.match_id or snapshot.version < move.version then
                wire.stop("invalid_response")
            end
            if snapshot.version == move.version and snapshot.state == "playing" then
                wire.stop("outcome_unknown")
            end
            return { snapshot = snapshot, source = "snapshot" }
        end
        node = route.owner
    end
    wire.stop("route_limit")
end

---Follow trusted owners. A lost reply permits only a read of the committed state.
function k.routed_move_https(nodes, entry, token, move)
    return wire.try(move_https, nodes, entry, token, move)
end

return k
