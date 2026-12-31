local http = require("socket.http")
local ltn12 = require("ltn12")
local json = require("dkjson")
local port = os.getenv("PORT") or "7350"
assert(port:match("^%d+$") and tonumber(port) <= 65535)
local base = "http://127.0.0.1:" .. port .. "/v1/rpc/"
http.TIMEOUT = 10

local function rpc(op, body, token)
  local data = next(body) and json.encode(body) or "{}"
  local headers = {
    ["Content-Type"] = "application/json",
    ["Content-Length"] = #data
  }
  if token then headers.Authorization = "Bearer " .. token end
  local chunks = {}
  local ok, status = http.request {
    url = base .. op, method = "POST", redirect = false,
    headers = headers, source = ltn12.source.string(data),
    sink = ltn12.sink.table(chunks)
  }
  assert(ok and status == 200, tostring(status))
  return assert(json.decode(table.concat(chunks)))
end

local player = rpc("auth.register", {name = "example_lua"})
local token = assert(player.token)
local save = {owner_id = player.id, version = 0, data = {level = 1}}
rpc("profile.put", save, token)
local profile = rpc("profile.get", {owner_id = player.id}, token)
rpc("auth.logout", {}, token)
print("level=" .. profile.data.level)
