-- Synchronous RFC 6455 client for local WebSockets. No background queue.
local wire = require("keldryon.wire")
local codec = require("keldryon.codec")
local mime = require("mime")
local rand = require("openssl.rand")
local digest = require("openssl.digest")

local function valid(condition)
    if not condition then wire.stop("invalid_response") end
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

local function receive(ws, v2, first)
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
                if v2 and close == 4002 then wire.stop("queue_full") end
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
    return codec.decode(table.concat(fragments))
end

local function verify(fields, key)
    local salt = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
    local accept = mime.b64(digest.new("sha1"):final(key .. salt))
    valid((fields.upgrade or ""):lower() == "websocket")
    valid((fields.connection or ""):lower() == "upgrade")
    valid(fields["sec-websocket-accept"] == accept)
    valid(not fields["sec-websocket-extensions"] and not fields["sec-websocket-protocol"])
end

return {
    send = send, receive = receive, verify = verify,
    key = function() return mime.b64(assert(rand.bytes(16))) end,
}
