local json = require("dkjson")

---@class Keldryon.Null
---@alias Keldryon.Json Keldryon.Null|string|number|boolean|table<string, Keldryon.Json>|Keldryon.Json[]
local null = json.null
local array, object = { __jsontype = "array" }, { __jsontype = "object" }
local codec = { null = null }

-- In untyped JSON, {} is an object. Preserve the distinction after a read, too.
function codec.array()
    return setmetatable({}, array)
end

local function safe(value)
    return value >= -9007199254740991 and value <= 9007199254740991
end

-- dkjson accepts extensions such as comments and missing commas. Require the
-- wire grammar and unique object keys before trusting a response or error.
local function parse(raw)
    local pos = 1
    local function peek()
        pos = raw:match("^[ \t\n\r]*()", pos)
        return raw:sub(pos, pos)
    end

    local function quoted()
        local start = pos
        assert(raw:sub(pos, pos) == '"')
        while true do
            pos = assert(raw:find('["\\%z\1-\31]', pos + 1))
            if raw:sub(pos, pos) == '"' then break end
            assert(raw:match('^\\["\\/bfnrt]', pos) or raw:match("^\\u%x%x%x%x", pos))
            pos = pos + 1
        end
        local text = json.decode(raw:sub(start, pos))
        assert(text and utf8.len(text))
        pos = pos + 1
        return text
    end

    local function read(depth)
        assert(depth <= 64)
        local char = peek()
        if char == '"' then return quoted() end
        if char == "[" or char == "{" then
            local list = char == "["
            local result = setmetatable({}, list and array or object)
            local stop = list and "]" or "}"
            pos = pos + 1
            if peek() ~= stop then
                while true do
                    local key = #result + 1
                    if not list then
                        key = quoted()
                        assert(result[key] == nil and peek() == ":")
                        pos = pos + 1
                    end
                    result[key] = read(depth + 1)
                    if peek() == stop then break end
                    assert(peek() == ",")
                    pos = pos + 1
                    peek()
                end
            end
            pos = pos + 1
            return result
        end
        if raw:sub(pos, pos + 3) == "null" then pos = pos + 4 return null end
        if raw:sub(pos, pos + 3) == "true" then pos = pos + 4 return true end
        if raw:sub(pos, pos + 4) == "false" then pos = pos + 5 return false end
        local start = pos
        pos = assert(raw:match("^%-?0()", pos) or raw:match("^%-?[1-9]%d*()", pos))
        pos = raw:match("^%.%d+()", pos) or pos
        pos = raw:match("^[eE][+-]?%d+()", pos) or pos
        local number = tonumber(raw:sub(start, pos - 1))
        assert(number and safe(number))
        return number
    end

    local result = read(1)
    assert(peek() == "")
    return result
end

function codec.decode(raw)
    local ok, result = pcall(parse, raw)
    if ok then return result end
end

-- Check the actual wire shape. Build bounded requests directly, without
-- invoking caller metatables or letting sparse tables turn into other data.
local function visit(root, schema, limit)
    local chunks = {}
    local function emit(text)
        if limit then
            limit = limit - #text
            assert(limit >= 0)
            chunks[#chunks + 1] = text
        end
    end
    local function write(value, shape, depth)
        assert(depth <= 64 and shape)
        if rawequal(value, null) then
            assert(shape == "json" or type(shape) == "string" and shape:sub(-1) == "?")
            return emit("null")
        end
        if type(shape) == "string" then
            shape = shape:gsub("%?$", "")
            assert(shape == "json" or type(value) == shape)
        else
            assert(type(value) == "table")
        end
        local kind = type(value)
        if kind == "string" then
            assert(not limit or #value <= limit)
            assert(utf8.len(value))
            if limit then emit(json.quotestring(value)) end
        elseif kind == "boolean" then
            emit(tostring(value))
        elseif kind == "number" then
            assert(safe(value))
            emit((("%.17g"):format(value):gsub(",", ".")))
        else
            assert(kind == "table")
            local tag = getmetatable(value)
            assert(tag == nil or tag == object or tag == array)
            local list = shape == "json" and (tag == array or type((next(value))) == "number")
                or type(shape) == "table" and shape[1] ~= nil
            if list then
                assert(tag ~= object)
                emit("[")
                local count = 0
                for key in next, value do
                    count = count + 1
                    assert(not limit or count <= limit)
                    assert(math.type(key) == "integer" and key >= 1)
                end
                for i = 1, count do
                    if i > 1 then emit(",") end
                    write(rawget(value, i), shape == "json" and shape or shape[1], depth + 1)
                end
                emit("]")
            else
                assert(tag ~= array)
                emit("{")
                local first = true
                for key, child in next, value do
                    if not first then emit(",") end
                    first = false
                    write(key, "string", depth + 1)
                    emit(":")
                    local field = shape == "json" and shape or shape[key] or shape[key .. "?"]
                    assert(shape == "json" or not key:find("?", 1, true))
                    write(child, field, depth + 1)
                end
                if shape ~= "json" then
                    for field in pairs(shape) do
                        assert(field:sub(-1) == "?" or rawget(value, field) ~= nil)
                    end
                end
                emit("}")
            end
        end
    end
    write(root, schema, 1)
    return table.concat(chunks)
end

function codec.encode(value, shape, limit)
    local ok, text = pcall(visit, value, shape, limit)
    if ok then return text end
end

function codec.matches(value, shape)
    return (pcall(visit, value, shape))
end

return codec
