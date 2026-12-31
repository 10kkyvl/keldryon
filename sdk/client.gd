# Runtime for the generated Godot 4.8 operations. All credentials stay in memory.
extends Node

const MAX_SAFE := 9007199254740991
const SERVER_ERRORS := [
	"invalid_input", "unauthorized", "forbidden", "admin_disabled", "not_found",
	"conflict", "object_limit", "too_large", "json_required", "rate_limited",
	"not_owner", "capacity_full", "budget_exceeded", "queue_full",
	"database_disabled", "unavailable", "region_unavailable"
]

var _port: int
var _credential: String
var _scope: String


func _init(port: int, scope := "public", credential := "") -> void:
	_port = port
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


func _request(op: String, scope: String, model: Dictionary, input: Dictionary) -> Dictionary:
	if _port < 1 or _port > 65535:
		return {"status": 0, "error": "invalid_port"}
	if scope != _scope:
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
	var http := HTTPRequest.new()
	http.max_redirects = 0
	http.timeout = 6.0
	http.body_size_limit = 4194304
	add_child(http)
	var url := "http://127.0.0.1:%d/v1/rpc/%s" % [_port, op]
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
