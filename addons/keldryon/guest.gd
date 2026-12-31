# Native Godot. Browser exports cannot set a WebSocket authorization header.
extends Node

const DEADLINE_MS := 6000
# The server allows 60 seconds of inactivity after admission.
const EVENT_WAIT_MS := 65000
const ERRORS := ["invalid_command", "invalid_text", "already_joined", "no_room",
	"not_member", "room_full", "room_limit", "unavailable"]

var id := 0
var room := ""
var _socket: WebSocketPeer
var _reading := false
var _opening := false
var _generation := 0


func _process(_delta: float) -> void:
	if _socket != null and _socket.get_ready_state() != WebSocketPeer.STATE_CLOSED:
		_socket.poll()


func _exit_tree() -> void:
	close()


func close() -> void:
	_generation += 1
	if _socket:
		_socket.close(-1)
		_socket = null
	id = 0
	room = ""


func _failure(code: String) -> Dictionary:
	close()
	return {"error": code}


static func _hex(value: Variant) -> bool:
	return value is String and value.length() == 32 and value.is_valid_hex_number(false) \
		and value == value.to_lower() and not value.begins_with("-") and not value.begins_with("+")


static func _id(value: Variant) -> bool:
	return (value is float or value is int) and value > 0 and value <= 9007199254740991 \
		and value == floor(value)


func open(port: int) -> Dictionary:
	if _opening or _reading or _socket != null:
		return {"error": "busy"}
	if port < 1 or port > 65535:
		return {"error": "invalid_port"}
	if not is_inside_tree():
		return {"error": "closed"}
	_opening = true
	var result := await _connect_guest(port)
	_opening = false
	return result


func _connect_guest(port: int) -> Dictionary:
	var deadline := Time.get_ticks_msec() + DEADLINE_MS
	var current := _generation
	var http := HTTPRequest.new()
	http.timeout = 6.0
	http.body_size_limit = 128
	http.max_redirects = 0
	add_child(http)
	var url := "http://127.0.0.1:%d/v1/guest" % port
	if http.request(url, PackedStringArray(), HTTPClient.METHOD_POST) != OK:
		http.queue_free()
		return _failure("transport")
	var response: Array = await http.request_completed
	http.queue_free()
	if current != _generation:
		return {"error": "closed"}
	if response[0] != HTTPRequest.RESULT_SUCCESS:
		return _failure("timeout" if response[0] == HTTPRequest.RESULT_TIMEOUT else "transport")
	if response[1] != 201:
		return _failure("ticket_limit" if response[1] == 429 else "unavailable")
	var ticket: String = response[3].get_string_from_ascii()
	if not _hex(ticket):
		return _failure("invalid_response")
	_socket = WebSocketPeer.new()
	_socket.max_queued_packets = 16
	_socket.inbound_buffer_size = 65536
	_socket.outbound_buffer_size = 65536
	_socket.handshake_headers = PackedStringArray(["Authorization: Bearer " + ticket])
	if _socket.connect_to_url("ws://127.0.0.1:%d/v1/ws" % port) != OK:
		return _failure("transport")
	return await _read(deadline, true)


func create() -> Error:
	return _send({"op": "create"})


func join(code: String) -> Error:
	return _send({"op": "join", "room": code})


func say(code: String, text: String) -> Error:
	return _send({"op": "say", "room": code, "text": text})


func leave() -> Error:
	return _send({"op": "leave"})


func _send(command: Dictionary) -> Error:
	if not _socket or id == 0 or _socket.get_ready_state() != WebSocketPeer.STATE_OPEN:
		return ERR_UNCONFIGURED
	var raw := JSON.stringify(command)
	if raw.to_utf8_buffer().size() > 4096:
		return ERR_INVALID_PARAMETER
	return _socket.send_text(raw)


func next() -> Dictionary:
	if _reading or _opening:
		return {"error": "busy"}
	if not _socket:
		return {"error": "closed"}
	_reading = true
	var result := await _read(Time.get_ticks_msec() + EVENT_WAIT_MS, false)
	_reading = false
	return result


func _read(deadline: int, opening: bool) -> Dictionary:
	var current := _generation
	while current == _generation and _socket != null:
		if _socket.get_available_packet_count() > 0:
			var packet := _socket.get_packet()
			if not _socket.was_string_packet() or packet.size() > 8192:
				return _failure("invalid_response")
			var decoded = JSON.parse_string(packet.get_string_from_utf8())
			if decoded is Dictionary:
				return _accept(decoded, opening)
			return _failure("invalid_response")
		if _socket.get_ready_state() == WebSocketPeer.STATE_CLOSED:
			return _failure("session_expired" if _socket.get_close_code() == 4001 else "transport")
		if Time.get_ticks_msec() >= deadline:
			return _failure("timeout")
		await get_tree().process_frame
	return {"error": "closed"}


func _accept(value: Dictionary, opening: bool) -> Dictionary:
	if not value.get("event") is String:
		return _failure("invalid_response")
	if opening:
		if value.size() != 2 or value.get("event") != "hello" or not _id(value.get("id")):
			return _failure("invalid_response")
		id = int(value.id)
		return {"event": "hello", "id": id}
	match value.get("event"):
		"joined":
			if room.is_empty() and value.size() == 2 and _hex(value.get("room")):
				room = value.room
				return value
		"left":
			if value.size() == 1:
				room = ""
				return value
		"message":
			if value.size() == 4 and not room.is_empty() and value.get("room") is String and value.room == room \
					and _id(value.get("from")) and value.get("text") is String \
					and not value.text.is_empty() and value.text.to_utf8_buffer().size() <= 1024:
				value.from = int(value.from)
				return value
		"error":
			if value.size() == 2 and value.get("code") in ERRORS:
				return value
	return _failure("invalid_response")
