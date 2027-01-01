# Runtime for the generated Godot 4.8 operations. All credentials stay in memory.
extends Node

const MAX_SAFE := 9007199254740991
const SERVER_ERRORS := [
	"invalid_input", "unauthorized", "forbidden", "admin_disabled", "not_found", "ticket_expired",
	"conflict", "object_limit", "too_large", "json_required", "rate_limited",
	"not_owner", "capacity_full", "budget_exceeded", "queue_full",
	"database_disabled", "unavailable", "region_unavailable"
]


# A private test CA is optional. Construct TLSOptions here so no SDK caller
# accidentally disables certificate or hostname verification.
class Endpoint:
	var address: String
	var ca: X509Certificate

	func _init(value: String, trusted_ca: X509Certificate = null):
		address = value
		ca = trusted_ca


static func https(address: String, ca: X509Certificate = null) -> Endpoint:
	return Endpoint.new(address, ca)


static func origin(target: Variant) -> String:
	if (target is int or target is float) and target >= 1 and target <= 65535 and target == int(target):
		return "http://127.0.0.1:%d" % target
	if not target is Endpoint or target.address.length() > 267:
		return ""
	var parts := RegEx.create_from_string("^https://([a-zA-Z0-9.-]+)(?::([1-9][0-9]{0,4}))?\\z").search(target.address)
	if not parts or parts.get_string(1).length() > 253 or parts.get_string(2).to_int() > 65535:
		return ""
	var label := RegEx.create_from_string("^[a-zA-Z0-9](?:[-a-zA-Z0-9]{0,61}[a-zA-Z0-9])?\\z")
	for part in parts.get_string(1).split("."):
		if not label.search(part):
			return ""
	return target.address


static func tls(target: Variant) -> TLSOptions:
	return TLSOptions.client(target.ca) if target is Endpoint else null


static func copy_target(target: Variant) -> Variant:
	return Endpoint.new(target.address, target.ca) if target is Endpoint else target


var _port: Variant
var _credential: String
var _scope: String


func _init(port: Variant, scope := "public", credential := "") -> void:
	_port = copy_target(port)
	_scope = scope
	_credential = credential


func _valid_credential() -> bool:
	if _scope == "public":
		return _credential.is_empty()
	var pattern := RegEx.new()
	var player := _scope == "player"
	if _scope == "server":
		pattern.compile("^arena_[a-f0-9]{64}\\z")
		return pattern.search(_credential) != null
	pattern.compile("^[a-f0-9]{64}\\z" if player else "^[A-Za-z0-9_-]{32,128}\\z")
	return pattern.search(_credential) != null


# Validate before serializing, since Godot would stringify non-JSON types.
static func _json(value: Variant, depth := 0) -> bool:
	if depth > 96:
		return false
	match typeof(value):
		TYPE_NIL, TYPE_BOOL, TYPE_STRING:
			return true
		TYPE_FLOAT, TYPE_INT:
			return value >= -MAX_SAFE and value <= MAX_SAFE
		TYPE_DICTIONARY:
			for key in value:
				if not key is String or not _json(value[key], depth + 1):
					return false
			return true
		TYPE_ARRAY:
			for item in value:
				if not _json(item, depth + 1):
					return false
			return true
	return false


static func _matches(value: Variant, shape: Variant) -> bool:
	if shape is String:
		if value == null and shape.ends_with("?"):
			return true
		match shape.trim_suffix("?"):
			"json": return true
			"number": return value is int or value is float
			"string": return value is String
			"boolean": return value is bool
		return false
	if shape is Array:
		if not value is Array:
			return false
		for item in value:
			if not _matches(item, shape[0]):
				return false
		return true
	if not value is Dictionary:
		return false
	var extra: int = value.size()
	for field in shape:
		var key: String = field.trim_suffix("?")
		if value.has(key):
			if not _matches(value[key], shape[field]):
				return false
			extra -= 1
		elif not field.ends_with("?"):
			return false
	return extra == 0


# Godot parses JSON numbers as doubles. Validate the range before converting
# integral values so IDs and revisions round-trip as integer JSON tokens.
static func _numbers(value: Variant) -> Variant:
	if value is float and value == floor(value):
		return int(value)
	if value is Array:
		for i in value.size():
			value[i] = _numbers(value[i])
	if value is Dictionary:
		for key in value:
			value[key] = _numbers(value[key])
	return value


static func decode(status: int, body: String, shape: Dictionary) -> Dictionary:
	var parser := JSON.new()
	if parser.parse(body) == OK and parser.data is Dictionary and _json(parser.data):
		var data: Dictionary = parser.data
		if status == 200 and _matches(data, shape):
			return {"status": 200, "data": _numbers(data)}
		if status >= 400 and data.size() == 1 and data.get("error") in SERVER_ERRORS:
			return {"status": status, "error": data.error}
	return {"status": status, "error": "invalid_response"}


func _request(op: String, scope: String, model: Dictionary, input: Dictionary, target: Variant = null, deadline := 0) -> Dictionary:
	if target == null:
		target = _port
	var base := origin(target)
	if base.is_empty():
		return {"status": 0, "error": "invalid_port"}
	if scope != _scope or (target is Endpoint and scope not in ["public", "player"]):
		return {"status": 0, "error": "invalid_operation"}
	if not _valid_credential():
		return {"status": 0, "error": "invalid_credentials"}
	if not _json(input) or not _matches(input, model.input):
		return {"status": 0, "error": "invalid_input"}
	if not is_inside_tree():
		return {"status": 0, "error": "transport"}
	var headers := PackedStringArray(["Content-Type: application/json"])
	if _scope != "public":
		headers.append("Authorization: Bearer " + _credential)
	var remaining := deadline - Time.get_ticks_msec()
	if deadline != 0 and remaining <= 0:
		return {"status": 0, "error": "timeout"}
	var http := HTTPRequest.new()
	if target is Endpoint:
		http.set_tls_options(tls(target))
	http.max_redirects = 0
	http.timeout = minf(6.0, remaining / 1000.0) if deadline else 6.0
	http.body_size_limit = 4194304
	add_child(http)
	var url := base + "/v1/rpc/" + op
	var encoded := JSON.stringify(_numbers(input.duplicate(true)), "", true, true)
	if http.request(url, headers, HTTPClient.METHOD_POST, encoded) != OK:
		http.queue_free()
		return {"status": 0, "error": "transport"}
	var result: Array = await http.request_completed
	http.queue_free()
	var status: int = result[1]
	if result[0] != HTTPRequest.RESULT_SUCCESS:
		var timed_out: bool = result[0] == HTTPRequest.RESULT_TIMEOUT
		return {"status": status, "error": "timeout" if timed_out else "transport"}
	return decode(status, result[3].get_string_from_utf8(), model.output)


# The routing reply selects a configured node ID. After a lost write we
# reconcile once by reading a snapshot. Never infer who made the move.
func routed_move(nodes: Dictionary, entry: String, command: Dictionary, timeout_ms := 6000) -> Dictionary:
	if _scope != "player" or not _valid_credential():
		return {"error": "invalid_credentials"}
	if nodes.is_empty() or nodes.size() > 128 or timeout_ms < 1 or timeout_ms > 15000:
		return {"error": "invalid_input"}
	if not nodes.has(entry):
		return {"error": "unknown_node"}
	var trusted := {}
	for key in nodes:
		if not key is String or origin(nodes[key]).is_empty() or typeof(nodes[key]) != typeof(_port):
			return {"error": "invalid_input"}
		trusted[key] = copy_target(nodes[key])
	var models: Dictionary = get_script().get_script_constant_map().get("MODELS", {})
	if not models.has("match.move") or not _json(command) or not _matches(command, models["match.move"].input):
		return {"error": "invalid_input"}
	var deadline := Time.get_ticks_msec() + timeout_ms
	var move := command.duplicate(true)
	var args := {"match_id": move.match_id}
	var visited := {}
	var node := entry
	for hop in 6:
		if not trusted.has(node):
			return {"error": "unknown_node"}
		if visited.has(node):
			return {"error": "route_loop"}
		visited[node] = true
		var route := await _request("match.route", "player", models["match.route"], args, trusted[node], deadline)
		if route.has("error"):
			return route
		if route.data.node != node:
			return {"error": "unknown_node"}
		if route.data.owner != null and route.data.owner != node:
			node = route.data.owner
			continue
		var reply := await _request("match.move", "player", models["match.move"], move, trusted[node], deadline)
		if reply.get("error") == "not_owner":
			visited.clear()
			node = entry
			continue
		var lost: bool = reply.get("error") in ["transport", "timeout", "unavailable"]
		if lost:
			reply = await _request("match.get", "player", models["match.get"], args, trusted[entry], deadline)
		if reply.has("error"):
			return reply
		if reply.data.match_id != move.match_id or (not lost and reply.data.version != move.version + 1):
			return {"error": "invalid_response"}
		if lost and reply.data.version == move.version and reply.data.state == "playing":
			return {"error": "outcome_unknown"}
		return {"snapshot": reply.data, "source": "snapshot" if lost else "reply"}
	return {"error": "route_limit"}
