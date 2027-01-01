-- One exchange per connection. No proxy, redirect or retry.
local socket = require("socket")
local wire = {}

---@class Keldryon.Error
---@field status integer
---@field code string
local failure = {
    __tostring = function(err)
        return ("Keldryon (%d, %s)"):format(err.status, err.code)
    end,
}

function wire.failure(code, status)
    return setmetatable({ code = code, status = status or 0 }, failure)
end

function wire.stop(code, status)
    error(wire.failure(code, status), 0)
end

-- Raw socket, JSON and callback errors can contain sensitive text.
function wire.try(fn, ...)
    local ok, result = pcall(fn, ...)
    if ok then return result end
    if getmetatable(result) == failure then return nil, result end
    return nil, wire.failure("transport")
end

function wire.port(port)
    return type(port) == "number" and math.tointeger(port) and port >= 1 and port <= 65535
end

-- The handle is opaque. Callers cannot change the destination of an existing bearer.
local secure = setmetatable({}, { __mode = "k" })

function wire.destination(value)
    return wire.port(value) or secure[value] ~= nil
end

local function address(origin)
    if type(origin) ~= "string" then return end
    local authority = origin:match("^https://([a-zA-Z0-9%.%-:]+)$")
    if not authority then return end
    local host, port = authority:match("^([^:]+):([0-9]+)$")
    if host then
        if not wire.port(tonumber(port)) or tostring(tonumber(port)) ~= port then return end
    else
        if authority:find(":") then return end
        host, port = authority, 443
    end
    if #host > 253 then return end
    local ip, count = host:match("^[0-9%.]+$") ~= nil, 0
    for label in (host .. "."):gmatch("([^%.]*)%.") do
        count = count + 1
        if #label < 1 or #label > 63 or label:match("^%-") or label:match("%-$") then return end
        if ip and (#label > 3 or tonumber(label) > 255 or tostring(tonumber(label)) ~= label) then return end
    end
    if ip and count ~= 4 then return end
    local last = host:match("([^.]+)$")
    if not ip and (last:match("^[0-9]+$") or last:match("^0[xX][0-9a-fA-F]*$")) then return end
    return { authority = authority, host = host:lower(), port = tonumber(port), ip = ip }
end

function wire.https(origin, ca_file)
    local dest = address(origin)
    if not dest then wire.stop("invalid_origin") end
    if type(ca_file) ~= "string" or ca_file == "" or ca_file:find("%z") then wire.stop("invalid_ca") end
    dest.context = require("ssl").newcontext({
        mode = "client", protocol = "any", verify = "peer", cafile = ca_file,
        options = { "no_sslv2", "no_sslv3", "no_tlsv1", "no_tlsv1_1" },
    })
    if not dest.context then wire.stop("invalid_ca") end
    local handle = {}
    secure[handle] = dest
    return handle
end

function wire.trusted(nodes)
    if type(nodes) ~= "table" or next(nodes) == nil then wire.stop("invalid_input") end
    local count = 0
    for id, dest in next, nodes do
        count = count + 1
        if count > 128 or type(id) ~= "string" or id == "" then wire.stop("invalid_input") end
        if not secure[dest] then wire.stop("invalid_origin") end
    end
end

-- LuaSec verifies the chain. Require a matching subjectAltName before sending any HTTP bytes.
local function matches(dest, certificate)
    local names = require("openssl.x509").new(certificate:pem()):getSubjectAlt()
    if not names then return false end
    for kind, value in pairs(names) do
        if dest.ip and kind == "IP" and value == dest.host then return true end
        if not dest.ip and kind == "DNS" then
            local name = value:lower()
            if name == dest.host then return true end
            local suffix = dest.host:match("^[^.]+(%.[^.]+%..+)$")
            if suffix and name == "*" .. suffix then return true end
        end
    end
    return false
end

function wire.deadline(seconds)
    return socket.gettime() + (seconds or 6)
end

local stream = {}
stream.__index = stream

function stream:close()
    if self.socket then
        self.socket:close()
        self.socket = nil
    end
end
stream.__close = stream.close

local function check(self, result, reason)
    if reason == "timeout" or socket.gettime() >= self.deadline then
        wire.stop("timeout", self.status)
    end
    if not result then wire.stop("transport", self.status) end
    return result
end

local function remaining(self)
    local seconds = self.deadline - socket.gettime()
    if seconds <= 0 then wire.stop("timeout", self.status) end
    check(self, self.socket:settimeout(seconds, "t"))
end

function stream:send(bytes)
    remaining(self)
    check(self, self.socket:send(bytes))
end

function stream:read(size)
    if size == 0 then return "" end
    remaining(self)
    return check(self, self.socket:receive(size))
end

-- LuaSocket's line reader has no length limit. Keep any read-ahead in the
-- socket's own buffer so that the first WebSocket frame cannot be lost.
function stream:line()
    local bytes = {}
    while self.budget > 0 do
        self.budget = self.budget - 1
        local char = self:read(1)
        if char == "\n" then
            if table.remove(bytes) ~= "\r" then wire.stop("invalid_response", self.status) end
            return table.concat(bytes)
        end
        bytes[#bytes + 1] = char
    end
    wire.stop("invalid_response", self.status)
end

local function headers(self)
    self.status = tonumber(self:line():match("^HTTP/1%.1 (%d%d%d) "))
    if not self.status then wire.stop("invalid_response") end
    if self.status >= 300 and self.status < 400 then wire.stop("transport") end
    local fields = {}
    while true do
        local line = self:line()
        if line == "" then break end
        local name, value = line:match("^([%w%-]+):[ \t]*(.-)[ \t]*$")
        if not name or fields[name:lower()] or value:find("[\r\n%z]") then
            wire.stop("invalid_response", self.status)
        end
        fields[name:lower()] = value
    end
    if fields["transfer-encoding"] then wire.stop("invalid_response", self.status) end
    return fields
end

function wire.exchange(port, deadline, path, token, body, upgrade_key, after, match)
    local conn <close> = setmetatable({
        socket = assert(socket.tcp4()), deadline = deadline, budget = 16384,
    }, stream)
    local dest = secure[port]
    if not dest and not wire.port(port) then wire.stop("invalid_port") end
    remaining(conn)
    check(conn, conn.socket:connect(dest and dest.host or "127.0.0.1", dest and dest.port or port))
    if dest then
        conn.socket = check(conn, require("ssl").wrap(conn.socket, dest.context))
        if not dest.ip then conn.socket:sni(dest.host) end
        remaining(conn)
        check(conn, conn.socket:dohandshake())
        check(conn, matches(dest, conn.socket:getpeercertificate()))
    end
    local request = {
        (upgrade_key and "GET " or "POST ") .. path .. " HTTP/1.1",
        "Host: " .. (dest and dest.authority or "127.0.0.1:" .. math.tointeger(port)),
    }
    if after ~= nil then
        request[#request + 1] = "Authorization: Resume " .. token
        request[#request + 1] = "X-Keldryon-After: " .. math.tointeger(after)
    elseif token then
        request[#request + 1] = "Authorization: Bearer " .. token
    end
    if match then
        request[#request + 1] = "X-Keldryon-Match: " .. math.tointeger(match)
    end
    if upgrade_key then
        request[#request + 1] = "Connection: Upgrade"
        request[#request + 1] = "Upgrade: websocket"
        request[#request + 1] = "Sec-WebSocket-Version: 13"
        request[#request + 1] = "Sec-WebSocket-Key: " .. upgrade_key
    else
        request[#request + 1] = "Connection: close"
        request[#request + 1] = "Content-Type: application/json"
        request[#request + 1] = "Content-Length: " .. #body
    end
    conn:send(table.concat(request, "\r\n") .. "\r\n\r\n" .. (body or ""))
    local fields = headers(conn)
    if upgrade_key and conn.status == 101 then
        local ws = setmetatable({ socket = conn.socket, deadline = deadline }, stream)
        conn.socket = nil
        return 101, fields, ws
    end

    -- A standalone worker may reject an upgrade without a body.
    if upgrade_key and path == "/arena" then return conn.status end
    -- Keldryon serves fixed-length HTTP bodies only.
    local length = tonumber((fields["content-length"] or ""):match("^%d+$"))
    local limit = path:sub(1, 8) == "/v1/rpc/" and 4 * 1024 * 1024 or 128
    if not length or length > limit then wire.stop("invalid_response", conn.status) end
    return conn.status, conn:read(length)
end

return wire
