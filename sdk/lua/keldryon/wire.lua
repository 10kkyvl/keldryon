-- One exchange per IPv4 loopback connection. No URL, proxy, redirect or retry.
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

function wire.exchange(port, deadline, path, token, body, upgrade_key)
    local conn <close> = setmetatable({
        socket = assert(socket.tcp4()), deadline = deadline, budget = 16384,
    }, stream)
    remaining(conn)
    check(conn, conn.socket:connect("127.0.0.1", port))
    local request = {
        (upgrade_key and "GET " or "POST ") .. path .. " HTTP/1.1",
        "Host: 127.0.0.1:" .. math.tointeger(port),
    }
    if token then request[#request + 1] = "Authorization: Bearer " .. token end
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

    -- Keldryon serves fixed-length HTTP bodies only.
    local length = tonumber((fields["content-length"] or ""):match("^%d+$"))
    local limit = path:sub(1, 8) == "/v1/rpc/" and 4 * 1024 * 1024 or 128
    if not length or length > limit then wire.stop("invalid_response", conn.status) end
    return conn.status, conn:read(length)
end

return wire
