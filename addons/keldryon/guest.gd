# Native Godot. Browser exports cannot set a WebSocket authorization header.
extends Node

const Client = preload("./client.gd")
const DEADLINE_MS := 6000
# The server allows 60 seconds of inactivity after admission.
const EVENT_WAIT_MS := 65000
const ERRORS := ["invalid_command", "invalid_text", "already_joined", "no_room",
	"not_member", "room_full", "room_limit", "unavailable"]

var id := 0
var room := ""
var cursor := 0
var next_sequence := 1
var gap := false
var _proof := ""
var _port: Variant
var _recoverable := false
var _socket: WebSocketPeer
var _reading := false
var _opening := false
var _generation := 0


func _process(_delta: float) -> void:
	if _socket != null and _socket.get_ready_state() != WebSocketPeer.STATE_CLOSED:
		_socket.poll()


func _exit_tree() -> void:
	close()


# Stop the transport and retain the in-memory seat until resume or close.
func disconnect_for_resume() -> void:
	_generation += 1
	if _socket:
		_socket.close(-1)
		_socket = null


func _forget_room() -> void:
	room = ""
	_proof = ""
	cursor = 0
	next_sequence = 1
	gap = false


func close() -> void:
	disconnect_for_resume()
	_forget_room()
	id = 0


func _failure(code: String) -> Dictionary:
	if not _proof.is_empty() and code in ["transport", "timeout"]:
		disconnect_for_resume()
	else:
		close()
	return {"error": code}


static func _hex(value: Variant) -> bool:
	return value is String and value.length() == 32 and value.is_valid_hex_number(false) \
		and value == value.to_lower() and not value.begins_with("-") and not value.begins_with("+")


static func _id(value: Variant) -> bool:
	return (value is float or value is int) and value > 0 and value <= 9007199254740991 \
		and value == floor(value)


func open(port: Variant, recoverable := false) -> Dictionary:
	if _opening or _reading or _socket != null:
		return {"error": "busy"}
	if Client.origin(port).is_empty():
		return {"error": "invalid_port"}
	if not is_inside_tree():
		return {"error": "closed"}
	close()
	_recoverable = recoverable
	_port = Client.copy_target(port)
	_opening = true
	var result := await _connect_guest(_port)
	_opening = false
	return result


func _connect_guest(port: Variant) -> Dictionary:
	var deadline := Time.get_ticks_msec() + DEADLINE_MS
	var current := _generation
	var http := HTTPRequest.new()
	http.timeout = 6.0
	http.body_size_limit = 128
	http.max_redirects = 0
	add_child(http)
	if not port is int:
		http.set_tls_options(Client.tls(port))
	var url := Client.origin(port) + "/v1/guest"
	if http.request(url, PackedStringArray(), HTTPClient.METHOD_POST) != OK:
		http.queue_free()
		return _failure("transport")
	var response: Array = await http.request_completed
	http.queue_free()
	if current != _generation:
		return {"error": "closed"}
	if response[0] != HTTPRequest.RESULT_SUCCESS:
		return _failure("timeout" if response[0] == HTTPRequest.RESULT_TIMEOUT else "transport")
	var ticket: String = response[3].get_string_from_ascii()
	if response[1] == 429:
		return _failure("rate_limited" if ticket == "rate_limited" else "ticket_limit")
	if response[1] != 201:
		return _failure("unavailable")
	if not _hex(ticket):
		return _failure("invalid_response")
	return await _upgrade(["Authorization: Bearer " + ticket], deadline)


func resume() -> Dictionary:
	if _opening or _reading or _socket != null:
		return {"error": "busy"}
	if not is_inside_tree() or _proof.is_empty():
		return {"error": "invalid_resume"}
	_opening = true
	var headers := ["Authorization: Resume " + _proof, "X-Keldryon-After: " + str(cursor)]
	var result := await _upgrade(headers, Time.get_ticks_msec() + DEADLINE_MS)
	_opening = false
	return result


func _upgrade(headers: Array, deadline: int) -> Dictionary:
	_socket = WebSocketPeer.new()
	_socket.max_queued_packets = 16
	_socket.inbound_buffer_size = 65536
	_socket.outbound_buffer_size = 65536
	_socket.handshake_headers = PackedStringArray(headers)
	var version := "v2" if _recoverable else "v1"
	var url := Client.origin(_port).replace("http:", "ws:").replace("https:", "wss:")
	if _socket.connect_to_url(url + "/" + version + "/ws", Client.tls(_port)) != OK:
		return _failure("transport")
	return await _read(deadline, true)


func create() -> Error:
	return _send({"op": "create"})


func join(code: String) -> Error:
	return _send({"op": "join", "room": code})


func say(code: String, text: String, seq := 0) -> Error:
	if _recoverable:
		if not _id(seq):
			return ERR_INVALID_PARAMETER
		return _send({"op": "say", "room": code, "text": text, "seq": seq})
	if seq != 0:
		return ERR_INVALID_PARAMETER
	return _send({"op": "say", "room": code, "text": text})


func leave() -> Error:
	return _send({"op": "leave"})


func _send(command: Dictionary) -> Error:
	if _opening or not _socket or id == 0 or _socket.get_ready_state() != WebSocketPeer.STATE_OPEN:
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
			match _socket.get_close_code():
				4001: return _failure("session_expired")
				4002: return _failure("queue_full")
			return _failure("transport")
		if Time.get_ticks_msec() >= deadline:
			return _failure("timeout")
		await get_tree().process_frame
	return {"error": "closed"}


func _accept_seat(value: Dictionary, restoring: bool) -> Dictionary:
	if not _hex(value.get("resume")) or not _hex(value.get("room")) or not _id(value.get("next")):
		return _failure("invalid_response")
	if not (_id(value.get("cursor")) or (value.get("cursor") is float and value.cursor == 0)):
		return _failure("invalid_response")
	if restoring:
		if value.size() != 7 or value.event != "resumed" or not _id(value.get("id")) or int(value.id) != id:
			return _failure("invalid_response")
		if value.room != room or value.resume == _proof or not value.get("gap") is bool or value.cursor < cursor:
			return _failure("invalid_response")
		gap = value.gap
	else:
		if value.size() != 5 or value.next != 1 or not room.is_empty():
			return _failure("invalid_response")
		room = value.room
	if not restoring or gap:
		cursor = int(value.cursor)
	_proof = value.resume
	next_sequence = int(value.next)
	value.erase("resume")
	value.cursor = int(value.cursor)
	value.next = next_sequence
	return value


func _accept(value: Dictionary, opening: bool) -> Dictionary:
	if not value.get("event") is String:
		return _failure("invalid_response")
	if opening:
		if not _proof.is_empty():
			return _accept_seat(value, true)
		if value.size() != 2 or value.get("event") != "hello" or not _id(value.get("id")):
			return _failure("invalid_response")
		id = int(value.id)
		return {"event": "hello", "id": id}
	match value.get("event"):
		"joined":
			if _recoverable:
				return _accept_seat(value, false)
			if room.is_empty() and value.size() == 2 and _hex(value.get("room")):
				room = value.room
				return value
		"left":
			if value.size() == 1:
				_forget_room()
				return value
		"message":
			if value.size() == (6 if _recoverable else 4) and not room.is_empty() and value.get("room") is String and value.room == room \
					and _id(value.get("from")) and value.get("text") is String \
					and not value.text.is_empty() and value.text.to_utf8_buffer().size() <= 1024:
				if _recoverable:
					if not _id(value.get("seq")) or not _id(value.get("cursor")) or value.cursor != cursor + 1:
						return _failure("invalid_response")
					cursor += 1
					value.cursor = cursor
					value.seq = int(value.seq)
					if value.from == id:
						next_sequence = maxi(next_sequence, value.seq + 1)
				value.from = int(value.from)
				return value
		"error":
			if value.size() == 2 and (value.get("code") in ERRORS or (_recoverable and value.get("code") == "invalid_sequence")):
				return value
	return _failure("invalid_response")
