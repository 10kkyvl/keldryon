local wire = require("keldryon.wire")
local codec = require("keldryon.codec")
local operations = require("keldryon.operations")
local k = { null = codec.null, array = codec.array }

local codes = {
    invalid_input = true, unauthorized = true, forbidden = true, admin_disabled = true,
    not_found = true, conflict = true, object_limit = true, too_large = true,
    json_required = true, rate_limited = true, not_owner = true, region_unavailable = true,
    capacity_full = true, budget_exceeded = true, queue_full = true,
    database_disabled = true, unavailable = true,
}

local function rpc(port, token, name, spec, input)
    local body = codec.encode(input, spec.input, 16384)
    if not body then wire.stop("invalid_input") end
    local status, raw = wire.exchange(port, wire.deadline(), "/v1/rpc/" .. name, token, body)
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
local function client(port, role, token)
    if not wire.port(port) then return nil, wire.failure("invalid_port") end
    if not valid(role, token) then return nil, wire.failure("invalid_credentials") end

    -- Keep the bearer, destination and role out of the public table.
    local result = {}
    function result:call(name, input)
        local spec = operations[name]
        if not spec or spec.role ~= role then return nil, wire.failure("invalid_operation") end
        return wire.try(rpc, port, token, name, spec, input)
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

return k
